//! The two pairs of `lmacProcessTxComplete`: a chain's completion taken, against ours
//! (`Mac::mac_tx_ends`, `Mac::take_mac_tx_completion` or `Mac::take_mac_block_ack_completion`,
//! `Mac::detach_completed_mac_tx`), which the port calls as a chain ends. One pair is of a frame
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

use std::collections::BTreeSet;

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::{Reg, Registers, Segment};
use oer_ip_espressif_wifi_mac_block::registers::{
    complete_clear, control_n, queue_state, tx_block_ack_bitmap_high_q2,
    tx_block_ack_bitmap_low_q2, tx_block_ack_control_sequence_q2,
    tx_block_ack_transmitter_address_high_q2,
};
use oer_ip_espressif_wifi_mac_block::{MacTxEnd, MacTxQueueIndex};
use oer_portable_machine_model::{Access, Direction, JournalLog, Width, offset};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{with_unit, words};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Datum, Devices, Made, Pair, Pointee, Start, Step, Structures, structure};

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
const FILL: u32 = 1 << 21 | 1 << QUEUE as u32;

/// The frame's structures, and the queues of the traffic identifiers.
const FRAME: Address<Space> = Address::new(0xfff8_1000);
const FLAGS: Address<Space> = Address::new(0xfff8_2000);
const LANES: Address<Space> = Address::new(0xfff8_3000);
/// The system's, and the queues'.
const POINTERS: [(&str, Pointee); 3] = {
    let [table, functions] = OPERATING_SYSTEM;
    [table, functions, ("pTxRx", Pointee::Given(LANES))]
};
/// The frame's flag of an aggregate.
const AGGREGATE: u32 = 1 << 19;

/// The word at `offset` of [`QUEUE`]'s structure, of 56 octets each.
const fn instance(offset: u32, value: u32) -> Datum {
    Datum {
        object: "our_instances",
        offset: Offset::new((QUEUE as u32).wrapping_mul(56).wrapping_add(offset)),
        value,
    }
}

/// A frame alone.
pub const SINGLE: Pair<Ended> = Pair {
    name: "single-ended",
    cases: &[Ended::Single],
    differences: &[
        ENDS_READ_TOGETHER,
        EACH_WORD_ONCE,
        "the queue is disabled, and read that it is",
    ],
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
        "the queue is disabled, and read that it is",
    ],
    ..BASE
};

const ENDS_READ_TOGETHER: &str = "the collisions and the timeouts are read with the completions";
const EACH_WORD_ONCE: &str = "a word is read once, and one whose value nothing takes is not";

const BASE: Pair<Ended> = Pair {
    name: "",
    vendor: "lmacProcessTxComplete",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::detach_completed_mac_tx",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &POINTERS,
    // The frame, the queue's number, and that the queue's chain is with the MAC.
    data: &[
        instance(0, FRAME.get()),
        instance(4, QUEUE as u32),
        instance(16, 1 << 16),
    ],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[],
    fill: FILL,
    models: super::mac_quiet::models,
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
    expected: super::Expected::Call(expected),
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
        structure(FLAGS, &[(0, &flags.to_le_bytes())]),
        structure(LANES, &[]),
    ]);
    segments
}

fn run_ours<'c>(
    ended: Ended,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    with_unit(log, memories, |mac| {
        let Some(MacTxEnd::Completed(completed)) = mac.mac_tx_ends().take(QUEUE) else {
            return Err("the queue has no completion".to_owned());
        };
        match ended {
            Ended::Single => {
                let _tx = mac.take_mac_tx_completion(completed);
            }
            Ended::Aggregate => {
                let _tx = mac.take_mac_block_ack_completion(completed);
            }
        }
        mac.detach_completed_mac_tx::<oer_soc_espressif_esp32s31_hal::layouts::DmaWindow>(QUEUE)
            .map_err(|error| format!("{error:?}"))
    })
    .map_err(|error| format!("{error:?}"))??;
    Ok(Made::accesses(log))
}

const ACKNOWLEDGE: Offset = offset!(complete_clear::OFFSET);
const QUEUE_STATE: Offset = offset!(queue_state::OFFSET);
/// The BlockAck, and the word that says whether one came.
const BLOCK_ACK: [Offset; 3] = [
    offset!(tx_block_ack_control_sequence_q2::OFFSET),
    offset!(tx_block_ack_bitmap_low_q2::OFFSET),
    offset!(tx_block_ack_bitmap_high_q2::OFFSET),
];
const ANSWERED: Offset = offset!(tx_block_ack_transmitter_address_high_q2::OFFSET);
/// The queue's control word, and the word of its configuration two before it, by which the vendor
/// asks whether the queue is armed for a Trigger. The queues' words go down from the first queue's.
const CONTROL: Offset = offset!(control_n::OFFSET + control_n::STRIDE);
const ARMED: Offset = offset!(control_n::OFFSET + control_n::STRIDE - 8);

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
/// 4. **The queue is disabled, and read that it is.** The vendor has no such step at a
///    completion: `hal_mac_txq_disable` is called by its three ends without one
///    (`lmacProcessCollisions_task`, `lmacDisableTransmit`, `lmacStopTransmit`). Ours makes the
///    release of the chain's memory an observed fact. This item is ours and not of the steps that
///    were run; its value is the word's fill, whose ENABLE and VALID are clear. SOURCE:
///    `HW_WIFIMAC_TX_DETACH_RELEASES_20261218`; Blobray `callers` of `hal_mac_txq_disable` on
///    `pin:esp32s31/libpp`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let accesses: Vec<Access> = vendor
        .iter()
        .filter_map(|step| match step {
            Step::Access(access) => Some(*access),
            _ => None,
        })
        .collect();
    let acknowledged = accesses
        .iter()
        .position(|access| access.offset == ACKNOWLEDGE)
        .unwrap_or(accesses.len());
    let (before, behind) = accesses.split_at(acknowledged);
    let of = |words: &'static [Offset], within: &[Access]| -> Vec<Access> {
        let named = within
            .iter()
            .filter(|access| words.contains(&access.offset));
        named.copied().collect()
    };

    let block_ack = of(&BLOCK_ACK, behind);
    let came = of(&[ANSWERED], before);
    let answered = came.first().filter(|_| !block_ack.is_empty());
    let mut seen = BTreeSet::from([ANSWERED, ARMED]);
    let mut once = before.iter().filter(|access| seen.insert(access.offset));

    let mut ours: Vec<Access> = once.next().into_iter().copied().collect();
    ours.extend(of(&[QUEUE_STATE], before).first());
    ours.extend(block_ack);
    ours.extend(answered);
    ours.extend(once);
    ours.extend(of(&[ACKNOWLEDGE], behind));
    ours.extend(
        [
            Direction::Read,
            Direction::Write,
            Direction::Read,
            Direction::Read,
        ]
        .map(|direction| Access {
            region: words::REGION,
            offset: CONTROL,
            width: Width::Word,
            direction,
            value: FILL,
        }),
    );
    ours.into_iter().map(Step::Access).collect()
}
