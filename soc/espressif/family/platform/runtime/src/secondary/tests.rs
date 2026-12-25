//! The launch's order and waits over a scripted hart and a ticking virtual
//! clock: each test has its own handshake model.

use core::cell::{Cell, RefCell};
use std::{vec, vec::Vec};

use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline, BootWait, WaitFailure};

use super::*;

/// A clock that advances one microsecond at every reading.
struct Ticking(VirtualClock);

impl Clock<oer_soc_espressif_family_boot::wait::Boot> for Ticking {
    fn now(&self) -> oer_soc_espressif_family_boot::wait::BootInstant {
        let now = self.0.now();
        self.0
            .advance(Duration::from_micros(1))
            .expect("test time fits");
        oer_soc_espressif_family_boot::wait::BootInstant::from_micros(now.as_micros())
    }
}

const fn wait(name: &'static str, micros: u64) -> BootWait {
    match BootWait::new(name, Duration::from_micros(micros)) {
        Ok(wait) => wait,
        Err(_) => panic!("a test wait has a nonzero bound"),
    }
}

const WAITS: LaunchWaits = LaunchWaits {
    entered: wait("secondary-entered", 100),
    ready: wait("secondary-ready", 100),
};

/// The hart as the boot hart sees it: it enters after `enter_after` reads of
/// `entered`, and reports ready (or faults) `ready_after` reads of `ready`
/// after the acknowledgement.
struct Hart {
    events: RefCell<Vec<&'static str>>,
    enter_after: Option<u32>,
    reads: Cell<u32>,
    acked: Cell<bool>,
    ready_after: Option<u32>,
    ready_reads: Cell<u32>,
    early_fault: Option<EarlyFault>,
    late_fault: Option<EarlyFault>,
}

impl Hart {
    fn new() -> Self {
        Self {
            events: RefCell::new(Vec::new()),
            enter_after: Some(3),
            reads: Cell::new(0),
            acked: Cell::new(false),
            ready_after: Some(3),
            ready_reads: Cell::new(0),
            early_fault: None,
            late_fault: None,
        }
    }
}

impl HandshakeView for Hart {
    fn entered(&self) -> u32 {
        if self.events.borrow().contains(&"release") {
            self.reads.set(self.reads.get() + 1);
        }
        match self.enter_after {
            Some(after) if self.reads.get() > after => ENTERED,
            _ => 0,
        }
    }
    fn ready(&self) -> u32 {
        if self.events.borrow().contains(&"release") && self.early_fault.is_some() {
            return FAULT;
        }
        if !self.acked.get() {
            return 0;
        }
        self.ready_reads.set(self.ready_reads.get() + 1);
        match self.ready_after {
            Some(after) if self.ready_reads.get() > after => {
                if self.late_fault.is_some() {
                    FAULT
                } else {
                    READY
                }
            }
            _ => 0,
        }
    }
    fn fault(&self) -> EarlyFault {
        self.early_fault
            .or(self.late_fault)
            .expect("a fault is reported")
    }
    fn acknowledge(&self) {
        self.events.borrow_mut().push("ack");
        self.acked.set(true);
    }
}

fn launch(hart: &Hart) -> Result<(), LaunchFailure<u8>> {
    let clock = Ticking(VirtualClock::starting_at(Instant::EPOCH));
    let budget = BootBudget::below(Duration::from_millis(1), Duration::from_secs(9))
        .expect("below the watchdog");
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, budget);
    run(
        hart,
        &deadline,
        WAITS,
        &mut (),
        |()| {
            hart.events.borrow_mut().push("release");
            Ok(7_u8)
        },
        |()| {
            hart.events.borrow_mut().push("retire");
            Ok(())
        },
        |grant| {
            assert_eq!(grant, 7);
            hart.events.borrow_mut().push("hand-over");
        },
    )
}

#[test]
fn a_launch_releases_waits_for_the_entry_retires_hands_over_acknowledges_and_waits_ready() {
    let hart = Hart::new();
    assert_eq!(launch(&hart), Ok(()));
    assert_eq!(
        *hart.events.borrow(),
        ["release", "retire", "hand-over", "ack"]
    );
}

#[test]
fn an_entry_that_never_reports_times_out_without_an_acknowledgement() {
    let mut hart = Hart::new();
    hart.enter_after = None;
    assert_eq!(
        launch(&hart),
        Err(LaunchFailure::NotEntered(WaitFailure::TimedOut(
            "secondary-entered"
        )))
    );
    assert_eq!(*hart.events.borrow(), ["release"]);
}

#[test]
fn an_early_fault_is_reported_with_its_observations_before_the_boot_word_retires() {
    let mut hart = Hart::new();
    let fault = EarlyFault {
        kind: EarlyKind::Pma as u32,
        cause: 0x103,
        pc: 0x0b40_0000,
        value: 0,
    };
    hart.early_fault = Some(fault);
    assert_eq!(launch(&hart), Err(LaunchFailure::EarlyFault(fault)));
    assert_eq!(*hart.events.borrow(), ["release"]);
}

#[test]
fn a_hart_that_never_reports_ready_or_faults_after_the_acknowledgement_fails() {
    let mut hart = Hart::new();
    hart.ready_after = None;
    assert_eq!(
        launch(&hart),
        Err(LaunchFailure::NotReady(WaitFailure::TimedOut(
            "secondary-ready"
        )))
    );
    let mut hart = Hart::new();
    let fault = EarlyFault {
        kind: EarlyKind::InterruptStack as u32,
        cause: 2,
        pc: 0,
        value: 0,
    };
    hart.late_fault = Some(fault);
    assert_eq!(launch(&hart), Err(LaunchFailure::EarlyFault(fault)));
    assert_eq!(
        *hart.events.borrow(),
        ["release", "retire", "hand-over", "ack"]
    );
}

#[test]
fn refused_releases_and_retirements_keep_their_platform_errors() {
    let hart = Hart::new();
    let clock = Ticking(VirtualClock::starting_at(Instant::EPOCH));
    let budget = BootBudget::below(Duration::from_millis(1), Duration::from_secs(9))
        .expect("below the watchdog");
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, budget);
    let refused = run(
        &hart,
        &deadline,
        WAITS,
        &mut (),
        |()| Err::<u8, u8>(3),
        |()| Ok(()),
        |_| panic!("no hand-over without a release"),
    );
    assert_eq!(refused, Err(LaunchFailure::Start(3)));
    let kept = run(
        &hart,
        &deadline,
        WAITS,
        &mut (),
        |()| {
            hart.events.borrow_mut().push("release");
            Ok::<u8, u8>(1)
        },
        |()| Err(9),
        |_| panic!("no hand-over after a kept boot word"),
    );
    assert_eq!(kept, Err(LaunchFailure::Start(9)));
    assert!(
        !hart.acked.get(),
        "no acknowledgement after a kept boot word"
    );
}

#[test]
fn each_failure_keeps_its_stage_and_observations_in_the_retained_words() {
    use crate::panic::FaultReason;
    let observe = |error: u8| [u32::from(error), 0xaa, 0xbb];
    let fault = EarlyFault {
        kind: 1,
        cause: 2,
        pc: 3,
        value: 4,
    };
    let cases: Vec<(LaunchFailure<u8>, FaultReason, [u32; 4])> = vec![
        (
            LaunchFailure::EarlyFault(fault),
            FaultReason::SecondaryEarlyFault,
            [1, 2, 3, 4],
        ),
        (
            LaunchFailure::Start(7),
            FaultReason::SecondaryLaunch,
            [4, 7, 0xaa, 0xbb],
        ),
        (
            LaunchFailure::NotEntered(WaitFailure::DeadlineExceeded("secondary-entered")),
            FaultReason::SecondaryLaunch,
            [5, 2, 0, 0],
        ),
        (
            LaunchFailure::NotReady(WaitFailure::TimedOut("secondary-ready")),
            FaultReason::SecondaryLaunch,
            [7, 1, 0, 0],
        ),
    ];
    for (failure, reason, words) in cases {
        assert_eq!(failure.diagnostic(observe), (reason, words));
    }
    assert_eq!(
        FaultReason::SecondaryEarlyFault.class(),
        oer_portable_records_diagnostics::fault::Class::UnexpectedHardware
    );
    assert_eq!(
        FaultReason::SecondaryLaunch.class(),
        oer_portable_records_diagnostics::fault::Class::ConfigurationBoot
    );
}

#[test]
fn the_handshake_reports_a_fault_after_its_observations() {
    let handshake = Handshake::new();
    handshake.report_fault(EarlyKind::Pmp, 1, 0, 0x1f);
    assert_eq!(HandshakeView::ready(&handshake), FAULT);
    assert_eq!(
        HandshakeView::fault(&handshake),
        EarlyFault {
            kind: EarlyKind::Pmp as u32,
            cause: 1,
            pc: 0,
            value: 0x1f
        }
    );
    handshake.acknowledge();
    assert_eq!(handshake.ack.load(Ordering::Acquire), ACK);
}
