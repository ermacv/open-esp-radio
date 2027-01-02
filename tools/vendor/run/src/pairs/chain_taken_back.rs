//! The two pairs of `lmacStopTransmit`: the vendor's stop of a queue's chain, against ours without
//! the timeout's edge (`TxQueues::take_back_tx`), which the port calls at a chain's bound and as its
//! gate closes. One pair is of a queue that waits for the air still, the other of one whose chain
//! the MAC has.
//!
//! Each expectation is of its case: a whole run does not say of a call whether the queue waited.
//!
//! What the vendor does with the frame of the chain (its buffers, their recycling, its instances'
//! counters) is no part of them: the instance is given without a frame.

use oer_analysis_journal_run::planes::Mark;
use oer_ip_espressif_wifi_mac_block::registers::control_n;
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Width};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{Devices, Made, Pair, Start, Step};

use oer_ip_espressif_wifi_mac_block::MacTxQueueIndex;

/// The queue whose chain is stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Of(MacTxQueueIndex);

const CASES: [Of; 5] = [
    Of(MacTxQueueIndex::Zero),
    Of(MacTxQueueIndex::One),
    Of(MacTxQueueIndex::Two),
    Of(MacTxQueueIndex::Three),
    Of(MacTxQueueIndex::Four),
];

/// A queue that waits: every word of ones, so VALID, the timeout's edge and the collision are up.
pub const WAITS: Pair<Of> = Pair {
    name: "chain-taken-back",
    differences: &[
        "VALID is asked first",
        "an edge and a collision that rose meanwhile are cleared",
    ],
    expected: super::Expected::Case(waits),
    ..BASE
};

/// A chain that the MAC has: VALID is clear.
pub const ON_AIR: Pair<Of> = Pair {
    name: "chain-on-air",
    starts: super::Starts::Its {
        fills: &[0, !control_n::VALID_MASK],
        why: "VALID is clear: a chain that waits is `chain-taken-back`'s",
    },
    differences: &["nothing is written over a chain that is on the air"],
    expected: super::Expected::Case(on_air),
    ..BASE
};

const BASE: Pair<Of> = Pair {
    name: "",
    vendor: "lmacStopTransmit",
    ours: "oer_ip_espressif_wifi_mac_block::transmit::TxQueues::take_back_tx",
    start: Start::Mac,
    first: None,
    arguments: |Of(queue)| vec![(super::Reg::A0, queue as u32)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::Its {
        fills: &[u32::MAX],
        why: "VALID is set, and an edge and a collision stand: a chain on the air is `chain-on-air`'s",
    },
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(<[Step]>::to_vec),
};

fn run_ours<'c>(
    Of(queue): Of,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let _stopped = mac
                .transmit::<oer_soc_espressif_esp32s31_root::layouts::DmaWindow>()
                .take_back_tx(queue, counter);
        },
    );
    Ok(Made::accesses(log))
}

/// The vendor's read of the queue's CONTROL behind its hold: whether the chain waits still.
fn asked(vendor: &[Step]) -> Option<Step> {
    let held = vendor
        .iter()
        .position(|step| matches!(step, Step::Time(_)))?;
    vendor
        .get(held..)?
        .iter()
        .find(|step| matches!(step, Step::Access(_)))
        .copied()
}

/// How ours differs from the vendor's `lmacStopTransmit` over a queue that waits, computed from the
/// vendor's steps, each of which stays:
///
/// 1. **VALID is asked first.** The vendor holds the channel off for every queue it is asked to
///    stop. Ours asks at each closing of a gate, when a chain is often on the air already, and
///    holds nothing off for that one ([`on_air`]). SOURCE: the owner's word, 2026-12-24, that a
///    chain which waits is taken back.
/// 2. **An edge and a collision that rose meanwhile are cleared**, behind the disable. The vendor's
///    function looks at neither. Ours was called by neither, and a bit left standing would be read
///    as the next chain's. SOURCE: `HW_WIFIMAC_TX_TIE_OF_TWO_QUEUES_20261225`: a collision's bit
///    stands until software clears it.
fn waits(Of(queue): Of, vendor: &[Step]) -> Vec<Step> {
    let access = |offset, direction, value| {
        Step::Access(RawAccess {
            region: regions::wifi_mac::REGION,
            offset,
            width: Width::Word,
            direction,
            value,
        })
    };
    let bit = 1_u32 << queue as u32;
    let collision = bit;
    let timeout = bit << 16;
    let mut ours: Vec<Step> = asked(vendor).into_iter().collect();
    ours.extend_from_slice(vendor);
    ours.extend([
        access(words::TX_QUEUE_STATE, Direction::Read, u32::MAX),
        access(words::TX_QUEUE_STATE_CLEAR, Direction::Write, timeout),
        access(words::TX_QUEUE_STATE_CLEAR, Direction::Write, collision),
    ]);
    ours
}

/// How ours differs over a chain that the MAC has: **nothing is written.** The vendor holds the
/// channel off and clears VALID, which is clear, and leaves the queue as it was. Ours reads that it
/// is and leaves the chain its end. SOURCE: the pinned `libpp.a`, `lmacStopTransmit`: the disable
/// (+0x60) is behind the branch of VALID (+0x5a).
fn on_air(_: Of, vendor: &[Step]) -> Vec<Step> {
    asked(vendor).into_iter().collect()
}
