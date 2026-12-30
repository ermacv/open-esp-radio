//! The pairs of the MAC's priorities before the coexistence's arbiter: a queue's (`hal_set_tx_pti`) and a received
//! beacon's, with its window and their end (`hal_set_rx_beacon_pti`, `hal_set_rx_beacon_time`,
//! `hal_clear_rx_beacon_pti`). Ours makes the vendor's accesses, each one; no program of ours asks for one of
//! them yet, so no whole run shows it.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_modem_pwr_block::{RxBeaconPriority, RxBeaconSpan, registers::WifiWords};
use oer_ip_espressif_wifi_mac_block::{
    MacTxPtiCount, MacTxPtiProgram, MacTxQueueIndex, Pti, with_open,
};
use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::JournalLog;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{Devices, Made, Pair, RunOurs, Start, Step};

/// A pair of these: nothing is read but the words, and nothing differs.
const fn exact<C: Copy + 'static>(
    name: &'static str,
    vendor: &'static str,
    ours: &'static str,
    cases: &'static [C],
    arguments: fn(C) -> Vec<(Reg, u32)>,
    run_ours: RunOurs<C>,
) -> Pair<C> {
    Pair {
        name,
        vendor,
        ours,
        start: Start::Mac,
        first: None,
        arguments,
        structures: None,
        pointers: &[],
        data: &[],
        stack: |_| super::Unwritten::Refused,
        answers: super::Answers::Left,
        cases,
        // Every bit beside a field is one, and between a pair's two cases each place of a value is zero once: what a store
        // keeps and what it clears are both seen.
        starts: super::Starts::ZerosAndOnes,
        models: super::as_written,
        run_ours,
        answered: &[],
        differences: &[],
        expected: super::Expected::Call(<[Step]>::to_vec),
    }
}

/// A queue and its priorities, by the vendor's arguments: the scheduler's, the four of the queue's word (its fields
/// 2, 1, 0 and 3) and the count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Queue(MacTxQueueIndex, [u8; 5], u16);

/// The pair of `hal_set_tx_pti`.
pub const QUEUE: Pair<Queue> = exact(
    "tx-priorities",
    "hal_set_tx_pti",
    "oer_ip_espressif_wifi_mac_block::Open::set_tx_pti",
    &[
        Queue(MacTxQueueIndex::Zero, [0x1, 0x2, 0x4, 0x8, 0x5], 0x123),
        Queue(MacTxQueueIndex::Four, [0xe, 0xd, 0xb, 0x7, 0xa], 0xedc),
    ],
    |Queue(queue, priorities, count)| {
        let arguments = core::iter::once(queue as u32)
            .chain(priorities.map(u32::from))
            .chain([u32::from(count)]);
        [
            Reg::A0,
            Reg::A1,
            Reg::constant::<12>(),
            Reg::constant::<13>(),
            Reg::constant::<14>(),
            Reg::constant::<15>(),
            Reg::constant::<16>(),
        ]
        .into_iter()
        .zip(arguments)
        .collect()
    },
    queue,
);

fn queue<'c>(
    Queue(queue, priorities, count): Queue,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let [scheduler_priority, pti_2, pti_1, pti_0, pti_3] =
        priorities.map(|priority| Pti::new(u32::from(priority)).ok_or("a priority has four bits"));
    let program = MacTxPtiProgram {
        scheduler_priority: scheduler_priority?,
        pti_2: pti_2?,
        pti_1: pti_1?,
        pti_0: pti_0?,
        pti_3: pti_3?,
        count: MacTxPtiCount::from_bits(
            U32::new(u32::from(count)).map_err(|_| "a count has twelve bits")?,
        ),
    };
    with_open(log, regions::wifi_mac::Instance, |mac| {
        mac.set_tx_pti(queue, program);
    });
    Ok(Made::accesses(log))
}

/// Wi-Fi's words of the power block over the run's journal.
fn power(
    log: &JournalLog<Devices, Mark>,
) -> WifiWords<
    oer_portable_machine_mmio::hook::Hooked<
        '_,
        JournalLog<Devices, Mark>,
        regions::modem_pwr::Instance,
    >,
> {
    WifiWords::new(Block::hooked(log))
}

/// A received beacon's two priorities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Beacon(u8, u8);

/// The pair of `hal_set_rx_beacon_pti`.
pub const BEACON: Pair<Beacon> = exact(
    "beacon-priorities",
    "hal_set_rx_beacon_pti",
    "oer_ip_espressif_modem_pwr_block::registers::WifiWords::set_rx_beacon_pti",
    &[Beacon(0x5, 0xa), Beacon(0xa, 0x5)],
    |Beacon(first, second)| vec![(Reg::A0, u32::from(first)), (Reg::A1, u32::from(second))],
    |Beacon(first, second), _, log| {
        let priority = |of| RxBeaconPriority::new(of).ok_or("a priority has four bits");
        power(log).set_rx_beacon_pti(priority(first)?, priority(second)?);
        Ok(Made::accesses(log))
    },
);

/// A beacon's window and its time, in microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spans(u16, u16);

/// The pair of `hal_set_rx_beacon_time`: of the time both store the second octet alone.
pub const TIME: Pair<Spans> = exact(
    "beacon-time",
    "hal_set_rx_beacon_time",
    "oer_ip_espressif_modem_pwr_block::registers::WifiWords::set_rx_beacon_time",
    &[Spans(0x1234, 0x5aff), Spans(0xedcb, 0xa500)],
    |Spans(window, time)| vec![(Reg::A0, u32::from(window)), (Reg::A1, u32::from(time))],
    |Spans(window, time), _, log| {
        let span = |micros| {
            RxBeaconSpan::new(Duration::from_micros(u64::from(micros)))
                .ok_or("a span has sixteen bits")
        };
        power(log).set_rx_beacon_time(span(window)?, span(time)?);
        Ok(Made::accesses(log))
    },
);

/// The one case: the function takes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Taken;

/// The pair of `hal_clear_rx_beacon_pti`, over words of zeros: the request is a bit set.
pub const CLEARED: Pair<Taken> = Pair {
    starts: super::Starts::ZerosAndOnes,
    ..exact(
        "beacon-priorities-cleared",
        "hal_clear_rx_beacon_pti",
        "oer_ip_espressif_modem_pwr_block::registers::WifiWords::clear_rx_beacon_pti",
        &[Taken],
        |Taken| Vec::new(),
        |Taken, _, log| {
            power(log).clear_rx_beacon_pti();
            Ok(Made::accesses(log))
        },
    )
};
