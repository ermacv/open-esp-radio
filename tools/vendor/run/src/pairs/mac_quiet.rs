//! The pair of `hal_mac_deinit`: the MAC asked to stop around a move of the
//! channel, against ours (the unit's `Open::quiet`), which the port's run calls.
//!
//! The way back, `ic_mac_init` against `OpenMac::resume`, is the vendor's
//! exactly and has no pair.

use core::cell::Cell;
use oer_portable_machine_model::offset;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::running;

use oer_analysis_journal_run::planes::{Mark, Time};
use oer_analysis_journal_run::run::Answered;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_wifi_mac_model::{
    activity::{BusyFor, MacActivityModel},
    interrupts::MacInterruptBank,
};
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{JournalLog, RunSteps};
use oer_portable_time_contracts_settle::{Ask, SettleCounter, SettleLimit};
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::with_mac_parts;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::left_out::{Gone, left_out};
use super::{Activity, Devices, Made, Pair, Start, Step};

/// How the MAC answers the request to stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Quiet {
    /// Idle at the first read after it.
    AtOnce,
    /// Busy for [`BUSY`] by this bit of `CONTROL` alone.
    BusyBy(u32),
}

/// The bits by which the vendor's loops find the MAC busy, as numbers and not by our facts' field:
/// a field too narrow would else be too narrow on both sides. That each of them holds the vendor
/// is what the cases show: a bit its loop does not ask would leave it no wait to compare.
const CASES: [Quiet; 4] = [
    Quiet::AtOnce,
    Quiet::BusyBy(1 << 13),
    Quiet::BusyBy(1 << 14),
    Quiet::BusyBy(1 << 15),
];

/// Past the hold that both sides make behind the request, 20 µs, and within our poll's 20 behind it.
/// Made up for the pair: a MAC on a board went idle within 3 µs, before either side looks.
const BUSY: oer_portable_machine_model::RunDuration =
    oer_portable_machine_model::RunDuration::from_micros(30);

/// The pair.
pub const PAIR: Pair<Quiet> = Pair {
    name: "mac-quiet",
    vendor: "hal_mac_deinit",
    ours: "oer_ip_espressif_wifi_mac_block::Open::quiet",
    start: Start::Mac,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    // No target wake time runs: ours has none.
    answered: &[("pm_is_twt_start", Answered::By(0))],
    differences: &[
        "the activity is not read before the request",
        "the poll of the activity has a bound",
        "a busy activity is read once before that poll",
    ],
    expected: super::Expected::Call(expected),
};

/// The models: the MAC busy as `case` says, every other word as written.
fn models(case: Quiet) -> Devices {
    let activity = match case {
        // Busy for no time: the word's own bits would say otherwise from ones.
        Quiet::AtOnce => Activity::Busy(MacActivityModel::new(
            regions::wifi_mac::REGION,
            BusyFor::Time(oer_portable_machine_model::RunDuration::from_micros(0)),
            FromFacts,
        )),
        Quiet::BusyBy(bit) => Activity::Busy(MacActivityModel::busy_by(
            regions::wifi_mac::REGION,
            BusyFor::Time(BUSY),
            bit,
            FromFacts,
        )),
    };
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        MacInterruptBank::as_written(regions::wifi_mac::REGION, activity),
    )
}

/// The run's counter, which tells the record where a poll of ours ended: at the next hold it is
/// asked, for a poll that ran out asks none. The comparison takes a wait's samples together by it.
struct PollEnds<'c> {
    counter: &'c crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    /// The record's accesses when the poll began.
    polls_from: Cell<Option<usize>>,
    /// Whether a poll was asked.
    polled: Cell<bool>,
}

impl SettleCounter for PollEnds<'_> {
    type Counter = RunSteps;

    fn begin(&self, ask: Ask) -> Ticks<RunSteps> {
        let accesses = self.log.accesses().len();
        if let Some(from) = self.polls_from.take() {
            self.log.mark(Mark::Polled {
                reads: u32::try_from(accesses.saturating_sub(from)).unwrap_or(u32::MAX),
                ready: true,
            });
        }
        if let Ask::Poll(_) = ask {
            self.polls_from.set(Some(accesses));
            self.polled.set(true);
        }
        self.counter.begin(ask)
    }

    fn cycles(&self, limit: SettleLimit) -> Ticks<RunSteps> {
        self.counter.cycles(limit)
    }

    fn sample(&self) -> Reading<RunSteps> {
        self.counter.sample()
    }
}

fn run_ours<'c>(
    case: Quiet,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let counter = PollEnds {
        counter,
        log,
        polls_from: Cell::new(None),
        polled: Cell::new(false),
    };
    with_mac_parts(log, |parts| {
        let mut open = running(parts.access);
        open.mac_mut()
            .quiet(&counter)
            .map_err(|busy| format!("{busy:?}"))?;
        // A case whose MAC was idle by the first look would compare nothing of its own.
        if counter.polled.get() != (case != Quiet::AtOnce) {
            return Err(format!("{case:?}: no wait where one was to be"));
        }
        // Before the MAC is let go, which stops its timers.
        Ok(Made::accesses(log))
    })
}

/// The word whose activity the vendor's stop asks: `CONTROL`.
const CONTROL: oer_portable_values_address_space::Offset =
    offset!(oer_ip_espressif_wifi_mac_block::registers::control::OFFSET);

/// The vendor's two reads of the activity that ours leaves out.
pub(super) const COUNTED: [Gone; 2] = [Gone::Read((regions::wifi_mac::REGION, CONTROL)); 2];

/// How ours differs from the vendor's `hal_mac_deinit`, computed from the
/// vendor's steps:
///
/// 1. **The activity is not read before the request.** The vendor's first two
///    reads of `CONTROL` go to two counters of its own
///    (`g_mac_deinit_rxing`, `g_mac_deinit_txing`), which decide nothing.
///    SOURCE: Blobray `function-records` of `hal_mac_deinit` on
///    `pin:esp32s31/libpp`: the reads at `+0x1c` and `+0x28`.
/// 2. **The poll of the activity has a bound.** The vendor's has none; ours
///    ends after 20 µs and tells its owner. A step's bound is compared only
///    where both sides state one, so the steps are the same. SOURCE:
///    `HW_WIFIMAC_STOP_THEN_WALKER_EDGE_20261119`, the activity idle 0.5 to
///    3 µs after the request.
/// 3. **A busy activity is read once before that poll.** Ours looks once behind the hold and polls
///    only a MAC that it found busy, so the poll's first read is a second access of the word. The
///    vendor's loop reads it in one place.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let steps = left_out(vendor, &COUNTED);
    let mut ours = Vec::with_capacity(steps.len().saturating_add(1));
    for (at, step) in steps.iter().enumerate() {
        // The wait follows the read that began it.
        if let (Step::Access(_), Some(Step::Time(Time::Wait { .. }))) =
            (step, steps.get(at.saturating_add(1)))
        {
            ours.push(*step);
        }
        ours.push(*step);
    }
    ours
}
