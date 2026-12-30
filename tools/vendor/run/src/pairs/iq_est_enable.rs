//! The pair of the estimator's start: the ROM's `phy_iq_est_enable`, which ends in the wait for its
//! measurement, against [`start_estimate`], over an estimator ready at once and over one that takes its time.

use oer_analysis_journal_run::planes::{Mark, Time};
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::estimator_ready_status;
use oer_ip_espressif_fe_model::estimator::{
    Accumulators, Activity, Estimator, EstimatorScript, Signal,
};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_portable_machine_model::{JournalLog, RunDuration, offset};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{Window, start_estimate, wait::Seen};
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::{Devices, Pair, Start, Step, found_at};

/// The word whose ready bit a sample reads.
const READY: Offset = offset!(estimator_ready_status::OFFSET);

/// The estimator of a case: the samples that find it busy, and those of them that find it active.
/// Counted in samples, for the vendor's loop is of two words ([`Readiness::BusyReads`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Busy {
    samples: u32,
    active: u32,
}

const CASES: [Busy; 3] = [
    Busy {
        samples: 0,
        active: 0,
    },
    Busy {
        samples: 3,
        active: 0,
    },
    Busy {
        samples: 3,
        active: 2,
    },
];

/// The window that the RX DC offset's calibration passes.
const WINDOW: u16 = 0xfff;

/// The pair.
pub const PAIR: Pair<Busy> = Pair {
    name: "iq-est-enable",
    vendor: "phy_iq_est_enable",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::start_estimate",
    start: Start::RomInLibrary,
    first: None,
    // SOURCE: Blobray `call-arguments --symbol phy_iq_est_enable` over `pin:esp32s31/libphy`: one, then the window.
    arguments: |_| vec![(Reg::A0, 1), (Reg::A1, u32::from(WINDOW))],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &["a microsecond is held behind each sample that is not ready"],
    expected: super::Expected::Call(expected),
};

fn models(case: Busy) -> Devices {
    let mut devices = super::as_written(case);
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::BusyReads(case.samples),
        beside: 0,
        activity: Activity::First(case.active),
        accumulators: Accumulators::Constant([0; 3]),
        signal: Signal::Constant([0; 4]),
    });
    devices
}

fn run_ours<'c>(
    _case: Busy,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let readiness = with_sensed_hardware(log, |hardware| {
        start_estimate::<_>(counter, hardware, const { Window::constant::<WINDOW>() })
    });
    match readiness.ready {
        Seen::Ready => Ok(super::Made::accesses(log)),
        Seen::NotReady => Err("the estimator was never ready".to_owned()),
    }
}

/// How ours differs from the vendor's `phy_iq_est_enable`, computed from the vendor's steps: the vendor's,
/// but **a microsecond is held behind each sample that is not ready** (`READINESS_POLL`). The vendor's loop
/// reads the ready word again at once, and has no end; ours has one, counted in its samples, and the holds
/// give it a length of time. So a hold stands ahead of each read of the ready word but the first. What a
/// sample reads beside it, the activity where it is not ready, is the vendor's exactly.
///
/// SOURCE: ROM `phy_iq_est_enable` (0x2f82_89d4); `CLAUDE.md`, "Execution" (a poll has a named count and
/// period).
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut sampled = false;
    let mut expected = Vec::with_capacity(vendor.len());
    for step in vendor {
        if found_at(step, fe::REGION, READY).is_some() {
            if sampled {
                expected.push(Step::Time(Time::Hold(RunDuration::from_micros(1))));
            }
            sampled = true;
        }
        expected.push(*step);
    }
    expected
}
