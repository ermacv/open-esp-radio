//! The two pairs of `lmacProcessTxComplete`: a chain's completion taken, against ours
//! (`TxQueues::tx_ends`, then `TxQueues::take_tx_completion` or
//! `TxQueues::take_block_ack_completion`), which the port calls as a chain ends. One pair is of a frame
//! alone that its ACK answered, the other of an aggregate that a BlockAck answered.
//!
//! **The frame.** The vendor's function takes its queue's structure in the ROM's data, and reads the
//! frame through two structures more. The pair lays them ([`given`]) with what the path to the end
//! needs, and zero elsewhere. SOURCE: Blobray `function-records` of `lmacProcessTxComplete`,
//! `lmacProcessTxSuccess`, `lmacProcessTxopQComplete` and `lmacEndFrameExchangeSequence` on
//! `pin:esp32s31/libpp`.
//!
//! **What the vendor does with the frame then** (its bitmap over the aggregate's frames, its
//! recycling, and the next frame that this starts) is no part of them: those calls are answered.
//!
//! **What no case runs**: a queue armed for a Trigger, which the port never arms. The vendor takes
//! such a queue's entries of the table of lengths back here.

use oer_ip_espressif_wifi_mac_block::with_open;

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::{Reg, Registers, Segment};
use oer_ip_espressif_wifi_mac_block::registers::{
    control_n, primary, queue_state, tx_block_ack_bitmap_high_q2, tx_block_ack_bitmap_low_q2,
    tx_block_ack_control_sequence_q2, tx_block_ack_transmitter_address_high_q2,
    tx_queue_information_q2,
};
use oer_ip_espressif_wifi_mac_block::{MacTxEnd, MacTxQueueIndex};
use oer_portable_machine_model::{JournalLog, offset};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::left_out::{Gone, left_out};
use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Datum, Devices, Made, Pair, Start, Step, Structures, structure, unused};
use crate::within::Within;

/// What ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ended {
    /// A frame alone, by its ACK.
    Single,
    /// An aggregate, by its BlockAck.
    Aggregate,
}

/// The queue whose chain ended. Its number is its bit's in the word of the completions.
const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Two;
/// What each word reads until it is written: the completion of [`QUEUE`] alone, and in the
/// words of what answered it that a BlockAck came (bit 21). The status is a success, no
/// queue is in a Trigger's flow, and the vendor's count of a TXOP's frames is none.
const FILL: u32 =
    tx_block_ack_transmitter_address_high_q2::BLOCK_ACK_RECEIVED_MASK | 1 << QUEUE as u32;

/// The frame's structures.
const FRAME: Address<Space> = Address::new(0xfff8_1000);
const FLAGS: Address<Space> = Address::new(0xfff8_2000);
/// The frame's flag of an aggregate.
const AGGREGATE: u32 = 1 << 19;

/// The word at `offset` of [`QUEUE`]'s structure, of 56 octets each.
const fn instance(at: Within, value: u32) -> Datum {
    Datum {
        object: "our_instances",
        offset: at.of_element(QUEUE as u32, 56),
        value,
    }
}

/// A frame alone.
pub const SINGLE: Pair<Ended> = Pair {
    name: "single-ended",
    cases: &[Ended::Single],
    differences: &[ENDS_READ_TOGETHER, EACH_WORD_ONCE],
    ..BASE
};

/// An aggregate.
pub const ENDED_AGGREGATE: Pair<Ended> = Pair {
    name: "aggregate-ended",
    cases: &[Ended::Aggregate],
    differences: &[
        ENDS_READ_TOGETHER,
        "the BlockAck is read before the completion is acknowledged, with whether it came",
        EACH_WORD_ONCE,
    ],
    ..BASE
};

const ENDS_READ_TOGETHER: &str = "the collisions and the timeouts are read with the completions";
const EACH_WORD_ONCE: &str = "a word is read once, and one whose value nothing takes is not";

const BASE: Pair<Ended> = Pair {
    name: "",
    vendor: "lmacProcessTxComplete",
    ours: "oer_ip_espressif_wifi_mac_block::transmit::TxQueues::take_tx_completion",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    // The frame, the queue's number, and that the queue's chain is with the MAC.
    data: &[
        instance(Within::octets(0), FRAME.get()),
        instance(Within::octets(4), QUEUE as u32),
        instance(Within::octets(16), 1 << 16),
    ],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[],
    starts: super::Starts::Its {
        fills: &[FILL],
        why: "one queue's completion stands, a success that a BlockAck answered",
    },
    models: super::as_written,
    run_ours,
    answered: &[
        ("wifi_assert", Answered::Computed(asserted)),
        ("wifi_gpio_debug", Answered::By(0)),
        ("esp_test_tx_tb_complete", Answered::By(0)),
        // The frame's way on: see the module.
        ("lmacRecycleMPDU", Answered::By(0)),
        ("ppTxqUpdateBitmap", Answered::By(0)),
        ("ppResortTxAMPDU", Answered::By(0)),
    ],
    differences: &[],
    expected: super::Expected::Case(expected),
};

/// The system's assertion: it returns where it holds. One that fails stops the run.
fn asserted(registers: &Registers) -> Option<Registers> {
    (registers.get(Reg::A0)? != 0).then_some(*registers)
}

fn given(ended: Ended) -> Vec<Segment> {
    let flags = match ended {
        Ended::Single => 0,
        Ended::Aggregate => AGGREGATE,
    };
    let mut segments = operating_system();
    segments.extend([
        structure(FRAME, &[(52, &FLAGS.get().to_le_bytes())]),
        structure(
            FLAGS,
            &[(0, &flags.to_le_bytes()), (4, unused(4)), (16, &[0; 4])],
        ),
    ]);
    segments
}

fn run_ours<'c>(
    ended: Ended,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let mut queues = mac.transmit::<oer_soc_espressif_esp32s31_root::layouts::DmaWindow>();
            let Some(MacTxEnd::Completed(completed)) = queues.tx_ends().take(QUEUE) else {
                return Err("the queue has no completion".to_owned());
            };
            match ended {
                Ended::Single => {
                    let _tx = queues.take_tx_completion(completed);
                }
                Ended::Aggregate => {
                    let _tx = queues.take_block_ack_completion(completed);
                }
            }
            Ok(())
        },
    )?;
    Ok(Made::accesses(log))
}

const QUEUE_STATE: Offset = offset!(queue_state::OFFSET);
/// The BlockAck, and the word that says whether one came.
const BLOCK_ACK: [Offset; 3] = [
    offset!(tx_block_ack_control_sequence_q2::OFFSET),
    offset!(tx_block_ack_bitmap_low_q2::OFFSET),
    offset!(tx_block_ack_bitmap_high_q2::OFFSET),
];
const ANSWERED: Offset = offset!(tx_block_ack_transmitter_address_high_q2::OFFSET);
/// The words of the queue's end that ours reads once each: what ended it, and its counts.
const INFORMATION: Offset = offset!(tx_queue_information_q2::OFFSET);
const COUNTS: Offset = offset!(primary::OFFSET + 5 * primary::STRIDE);
/// The word of the queue's configuration, two before its control word, by which the vendor
/// asks whether the queue is armed for a Trigger. The queues' words go down from queue seven's.
const ARMED: Offset = offset!(control_n::OFFSET + 5 * control_n::STRIDE - 8);

/// The vendor's reads that ours leaves out, the third of [`expected`]'s items: a word again, or one whose value nothing
/// takes.
pub(super) fn gone(ended: Ended) -> Vec<Gone> {
    let read = |offset| Gone::Read((regions::wifi_mac::REGION, offset));
    // Whether an answer came is asked three times, of a frame alone for the log.
    let (asked, behind) = match ended {
        Ended::Single => (3, 1),
        Ended::Aggregate => (2, 2),
    };
    let mut gone = vec![read(ANSWERED); asked];
    gone.extend([read(INFORMATION); 2]);
    gone.extend([read(COUNTS); 4]);
    gone.push(read(ARMED));
    // Behind the acknowledgement: the frames of a TXOP, and of an aggregate its width.
    gone.extend(vec![read(COUNTS); behind]);
    gone
}

/// How ours differs from the vendor's `lmacProcessTxComplete`, computed from the vendor's steps:
///
/// 1. **The collisions and the timeouts are read with the completions.** The vendor has a
///    function for each of the three, which its interrupt's causes call. Ours reads both words at
///    each entry, once, and gives each queue the end that it has. SOURCE:
///    `HW_WIFIMAC_TX_TIE_OF_TWO_QUEUES_20261225`.
/// 2. **The BlockAck is read before the completion is acknowledged.** The vendor acknowledges
///    first (+0x14a) and reads the BlockAck behind its dispatch, in
///    `lmacEndFrameExchangeSequence` (+0x158). Neither order is known to be needed: neither side
///    starts the queue between the two. Ours reads with it whether one came, which the vendor
///    reads for its log alone. A frame alone has no such step on either side.
/// 3. **A word is read once, and one whose value nothing takes is not.** The vendor loads a word
///    for each field of it; it asks for a queue armed for a Trigger, which ours never arms
///    (`hal_mac_tx_clr_mplen`), and behind the acknowledgement for the frames of a TXOP
///    (`hal_mac_get_txq_pmd`) and for the aggregate's width (`hal_mac_tx_is_cbw40`).
///
/// Neither side writes the queue's control word behind a completion: the MAC has cleared it and let the
/// chain go. SOURCE: `HW_WIFIMAC_TX_COMPLETION_RELEASES_20261227`; Blobray `callers` of
/// `hal_mac_txq_disable` on `pin:esp32s31/libpp`, its three ends without a completion.
fn expected(ended: Ended, vendor: &[Step]) -> Vec<Step> {
    let mut kept = left_out(vendor, &gone(ended)).into_iter();
    let mut ours: Vec<Step> = kept.next().into_iter().collect();
    let mut rest: Vec<Step> = kept.collect();
    let of = |words: &'static [Offset]| {
        move |step: &Step| {
            matches!(step, Step::Access(access)
                if access.region == regions::wifi_mac::REGION && words.contains(&access.offset))
        }
    };
    // The collisions' and the timeouts' word is read here too, and again in its place.
    ours.extend(rest.iter().copied().find(of(&[QUEUE_STATE])));
    // These go ahead of the rest: the BlockAck with whether one came, and of the information's three reads the first.
    for words in [&BLOCK_ACK[..], &[ANSWERED], &[INFORMATION]] {
        ours.extend(rest.extract_if(.., |step| of(words)(step)));
    }
    ours.extend(rest);
    ours
}
