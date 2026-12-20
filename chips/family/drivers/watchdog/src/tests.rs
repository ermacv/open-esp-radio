//! The sequences over a recording fake of the register traits: each test
//! checks which fields are written in which order, never a word's address.

use core::{cell::RefCell, num::NonZeroU32};
use std::vec::Vec;

use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualClock;

use super::{
    Access, LOCK, MainConfig, MainStageAction, MainWatchdog, MainWatchdogEnable,
    MainWatchdogRegisters, MicrosecondTick, Microseconds, ResetLength, RtcStageAction, RtcWatchdog,
    RtcWatchdogArm, RtcWatchdogRegisters, StoppedMainWatchdog, SuperWatchdog,
    SuperWatchdogRegisters, WRITE_KEY, WriteProtected,
    deadline::DeadlineWatchdog,
    policy::{DeadlineBudget, DeadlineError},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    Key(u32),
    Configure(MainConfig),
    Running { enabled: bool, flash_boot: bool },
    Prescale(u16),
    ResetDivider,
    Stage0(u32),
    Feed,
    Latch,
    AutoFeed(bool),
    Hold(u32),
    Action(RtcStageAction),
    PauseInSleep(bool),
}

/// The registers' writes, shared with the test that reads them.
#[derive(Default)]
struct Log(RefCell<Vec<Op>>);

impl Log {
    fn take(&self) -> Vec<Op> {
        self.0.take()
    }
}

struct Recorder<'a>(&'a Log);

impl Recorder<'_> {
    fn record(&mut self, op: Op) {
        self.0.0.borrow_mut().push(op);
    }
}

impl WriteProtected for Recorder<'_> {
    fn store_write_key(&mut self, _: Access<'_>, key: u32) {
        self.record(Op::Key(key));
    }
}

impl MainWatchdogEnable for Recorder<'_> {
    fn set_running(&mut self, _: Access<'_>, enabled: bool, flash_boot: bool) {
        self.record(Op::Running {
            enabled,
            flash_boot,
        });
    }
    fn latch(&mut self, _: Access<'_>) {
        self.record(Op::Latch);
    }
}

impl MainWatchdogRegisters for Recorder<'_> {
    fn configure(&mut self, _: Access<'_>, config: MainConfig) {
        self.record(Op::Configure(config));
    }
    fn set_prescale(&mut self, _: Access<'_>, prescale: u16) {
        self.record(Op::Prescale(prescale));
    }
    fn reset_divider(&mut self, _: Access<'_>) {
        self.record(Op::ResetDivider);
    }
    fn set_stage0_timeout(&mut self, _: Access<'_>, ticks: u32) {
        self.record(Op::Stage0(ticks));
    }
    fn feed(&mut self, _: Access<'_>) {
        self.record(Op::Feed);
    }
}

impl RtcWatchdogRegisters for Recorder<'_> {
    fn set_running(&mut self, _: Access<'_>, enabled: bool, flash_boot: bool) {
        self.record(Op::Running {
            enabled,
            flash_boot,
        });
    }
}

impl RtcWatchdogArm for Recorder<'_> {
    fn set_stage0_hold(&mut self, _: Access<'_>, hold: u32) {
        self.record(Op::Hold(hold));
    }
    fn set_stage0_action(&mut self, _: Access<'_>, action: RtcStageAction) {
        self.record(Op::Action(action));
    }
    fn feed(&mut self, _: Access<'_>) {
        self.record(Op::Feed);
    }
    fn set_pause_in_sleep(&mut self, _: Access<'_>, paused: bool) {
        self.record(Op::PauseInSleep(paused));
    }
}

impl SuperWatchdogRegisters for Recorder<'_> {
    fn set_auto_feed(&mut self, _: Access<'_>, enabled: bool) {
        self.record(Op::AutoFeed(enabled));
    }
}

const STOP: [Op; 4] = [
    Op::Key(WRITE_KEY),
    Op::Running {
        enabled: false,
        flash_boot: false,
    },
    Op::Latch,
    Op::Key(LOCK),
];

fn tick() -> MicrosecondTick {
    MicrosecondTick::from_source_hz(40_000_000).expect("40 MHz is whole megahertz")
}

fn owned(log: &Log) -> MainWatchdog<Recorder<'_>> {
    let watchdog = MainWatchdog::new(Recorder(log), tick());
    assert_eq!(log.take(), STOP, "taking the watchdog stops it");
    watchdog
}

const ARM: [Op; 9] = [
    Op::Key(WRITE_KEY),
    Op::Prescale(40),
    Op::ResetDivider,
    Op::Stage0(100),
    Op::Latch,
    Op::Feed,
    Op::Configure(MainConfig::SYSTEM_RESET_ON_STAGE0),
    Op::Latch,
    Op::Key(LOCK),
];

#[test]
fn a_main_watchdog_is_stopped_latched_and_locked_when_taken() {
    let log = Log::default();
    let _watchdog = owned(&log);
}

#[test]
fn arming_latches_the_timeout_before_the_feed_and_the_enable_after_it() {
    let log = Log::default();
    let mut watchdog = owned(&log);
    watchdog.arm_system_reset(Microseconds::new(NonZeroU32::new(100).expect("nonzero")));
    assert_eq!(log.take(), ARM);
    let config = MainConfig::SYSTEM_RESET_ON_STAGE0;
    assert!(config.enabled && !config.flash_boot);
    assert_eq!(
        config.stages.map(MainStageAction::code),
        [3, 0, 0, 0],
        "stage 0 resets the system, the others do nothing"
    );
    assert_eq!(config.cpu_reset_length, ResetLength::Longest);
    assert_eq!(config.system_reset_length.code(), 7);
}

#[test]
fn disabling_latches_the_stop_on_every_chip() {
    let log = Log::default();
    let mut watchdog = owned(&log);
    watchdog.disable();
    assert_eq!(log.take(), STOP);
}

#[test]
fn every_session_latches_and_locks_however_it_ends() {
    let log = Log::default();
    let mut watchdog = owned(&log);
    let fed = [Op::Key(WRITE_KEY), Op::Feed, Op::Latch, Op::Key(LOCK)];

    watchdog.with_unlocked(|session| session.feed());
    assert_eq!(log.take(), fed, "a completed session");

    let early = |session: &mut super::MainSession<'_, Recorder<'_>>, leave: bool| {
        session.feed();
        if leave {
            return Err(());
        }
        session.stop();
        Ok(())
    };
    assert_eq!(
        watchdog.with_unlocked(|session| early(session, true)),
        Err(())
    );
    assert_eq!(log.take(), fed, "an early return");

    let panicked = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
        watchdog.with_unlocked(|session| {
            session.feed();
            panic!("an operation that panics");
        })
    }));
    assert!(panicked.is_err());
    assert_eq!(log.take(), fed, "a panic");

    watchdog.with_unlocked(|_| ());
    assert_eq!(
        log.take(),
        [Op::Key(WRITE_KEY), Op::Latch, Op::Key(LOCK)],
        "an empty session"
    );
}

#[test]
fn a_main_watchdog_without_its_clock_is_only_stopped() {
    let log = Log::default();
    let mut watchdog = StoppedMainWatchdog::new(Recorder(&log));
    assert_eq!(log.take(), STOP, "taking it stops it");
    watchdog.disable();
    assert_eq!(log.take(), STOP);
}

#[test]
fn the_rtc_watchdog_stops_by_field_and_relocks() {
    let log = Log::default();
    let mut watchdog = RtcWatchdog::new(Recorder(&log));
    assert!(log.take().is_empty(), "taking it writes nothing");
    watchdog.disable();
    assert_eq!(
        log.take(),
        [
            Op::Key(WRITE_KEY),
            Op::Running {
                enabled: false,
                flash_boot: false,
            },
            Op::Key(LOCK),
        ]
    );
}

#[test]
fn the_super_watchdog_sets_only_its_automatic_feed() {
    let log = Log::default();
    let mut watchdog = SuperWatchdog::new(Recorder(&log));
    assert!(log.take().is_empty(), "taking it writes nothing");
    watchdog.feed_automatically();
    assert_eq!(
        log.take(),
        [Op::Key(WRITE_KEY), Op::AutoFeed(true), Op::Key(LOCK)]
    );
}

#[test]
fn a_microsecond_tick_needs_whole_megahertz_the_prescaler_holds() {
    let prescale = |hz| MicrosecondTick::from_source_hz(hz).map(MicrosecondTick::prescale);
    assert_eq!(prescale(40_000_000), Some(40));
    assert_eq!(prescale(48_000_000), Some(48));
    assert_eq!(prescale(26_500_000), None);
    assert_eq!(prescale(500_000), None);
    assert_eq!(prescale(0), None);
}

fn budget(micros: u32) -> DeadlineBudget {
    DeadlineBudget::from_micros(NonZeroU32::new(micros).expect("nonzero"))
}

#[test]
fn a_timely_completion_disarms_and_returns_the_watchdog() {
    let log = Log::default();
    let clock = VirtualClock::<1>::new();
    let service = DeadlineWatchdog::new(owned(&log), &clock);
    let lease = service.arm(budget(100)).expect("first arm");
    assert_eq!(log.take(), ARM);
    clock
        .advance(Duration::from_micros(99))
        .expect("the virtual clock advances");
    let service = lease.complete().expect("completion before the deadline");
    assert_eq!(log.take(), STOP, "completion stops and latches");
    let _lease = service
        .arm(budget(100))
        .expect("the returned owner arms again");
    assert_eq!(log.take(), ARM);
}

#[test]
fn a_late_completion_leaves_reset_armed() {
    let log = Log::default();
    let clock = VirtualClock::<1>::new();
    let service = DeadlineWatchdog::new(owned(&log), &clock);
    let lease = service.arm(budget(100)).expect("first arm");
    assert_eq!(log.take(), ARM);
    clock
        .advance(Duration::from_micros(100))
        .expect("the virtual clock advances");
    let (_lease, error) = lease.complete().expect_err("the deadline passed");
    assert_eq!(error, DeadlineError::Expired);
    assert!(log.take().is_empty(), "the watchdog stays armed");
}

#[test]
fn the_rtc_watchdog_arms_its_hold_before_the_feed_and_the_enable_last() {
    let log = Log::default();
    let watchdog = RtcWatchdog::new(Recorder(&log)).arm_rtc_reset(612_000);
    assert_eq!(
        log.take(),
        [
            Op::Key(WRITE_KEY),
            Op::Hold(612_000),
            Op::Action(RtcStageAction::ResetRtc),
            Op::Feed,
            Op::Running {
                enabled: true,
                flash_boot: false,
            },
            Op::Key(LOCK),
        ]
    );
    assert_eq!(RtcStageAction::ResetRtc.code(), 4);
    let mut watchdog = watchdog;
    watchdog.feed();
    assert_eq!(log.take(), [Op::Key(WRITE_KEY), Op::Feed, Op::Key(LOCK)]);
}

#[test]
fn the_rtc_watchdog_armed_in_place_writes_the_words_of_its_arm_in_their_order() {
    let log = Log::default();
    let _armed = RtcWatchdog::new(Recorder(&log)).arm_rtc_reset(612_000);
    let consumed = log.take();
    let mut watchdog = RtcWatchdog::new(Recorder(&log));
    watchdog.arm(612_000);
    assert_eq!(log.take(), consumed);
}

#[test]
fn the_armed_rtc_watchdog_counts_through_sleep_only_when_asked_under_its_key() {
    let log = Log::default();
    let mut watchdog = RtcWatchdog::new(Recorder(&log)).arm_rtc_reset(1);
    assert!(
        !log.take()
            .iter()
            .any(|op| matches!(op, Op::PauseInSleep(_))),
        "arming keeps the sleep pause"
    );
    watchdog.pause_in_sleep(false);
    assert_eq!(
        log.take(),
        [Op::Key(WRITE_KEY), Op::PauseInSleep(false), Op::Key(LOCK)]
    );
}

#[test]
fn the_armed_rtc_watchdog_changes_its_stage_0_action_under_its_key() {
    let log = Log::default();
    let mut watchdog = RtcWatchdog::new(Recorder(&log)).arm_rtc_reset(1);
    log.take();
    watchdog.stage0_action(RtcStageAction::ResetSystem);
    assert_eq!(
        log.take(),
        [
            Op::Key(WRITE_KEY),
            Op::Action(RtcStageAction::ResetSystem),
            Op::Key(LOCK)
        ]
    );
    assert_eq!(RtcStageAction::ResetSystem.code(), 3);
}

#[test]
fn the_armed_rtc_watchdog_is_fed_every_period_while_its_task_is_polled() {
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    let log = Log::default();
    let clock = VirtualClock::<1>::new();
    let watchdog = RtcWatchdog::new(Recorder(&log)).arm_rtc_reset(1);
    log.take();
    let mut feeding = pin!(watchdog.feed_every(&clock, Duration::from_millis(1_000)));
    let mut context = Context::from_waker(Waker::noop());
    let fed = [Op::Key(WRITE_KEY), Op::Feed, Op::Key(LOCK)];
    assert!(feeding.as_mut().poll(&mut context).is_pending());
    assert_eq!(log.take(), fed, "the first poll feeds");
    clock
        .advance(Duration::from_millis(999))
        .expect("the virtual clock advances");
    assert!(feeding.as_mut().poll(&mut context).is_pending());
    assert!(log.take().is_empty(), "no feed before the period");
    clock
        .advance(Duration::from_millis(1))
        .expect("the virtual clock advances");
    assert!(matches!(feeding.as_mut().poll(&mut context), Poll::Pending));
    assert_eq!(log.take(), fed, "one feed per period");
}

#[test]
fn cancellation_and_forgetting_never_disarm_a_platform_reset_lease() {
    let log = Log::default();
    let clock = VirtualClock::<1>::new();
    let lease = DeadlineWatchdog::new(owned(&log), &clock)
        .arm(budget(100))
        .unwrap();
    assert_eq!(log.take(), ARM);
    // The lease has no destructor: letting it go and forgetting it are the
    // same, and neither runs any code.
    assert!(no_destructor(&lease));
    clock.advance(Duration::from_micros(100)).unwrap();
    assert!(log.take().is_empty(), "abandonment never writes or disarms");
}

/// Whether letting a value of `T` go runs no code.
fn no_destructor<T>(_: &T) -> bool {
    !core::mem::needs_drop::<T>()
}

#[test]
fn a_platform_reset_lease_retains_the_original_budget_and_refuses_late_completion() {
    for elapsed in [100, 101] {
        let log = Log::default();
        let clock = VirtualClock::<1>::new();
        let lease = DeadlineWatchdog::new(owned(&log), &clock)
            .arm(budget(100))
            .unwrap();
        assert_eq!(log.take(), ARM);
        clock.advance(Duration::from_micros(elapsed)).unwrap();
        let (lease, error) = lease.complete().unwrap_err();
        assert_eq!(error, DeadlineError::Expired);
        drop(lease);
        assert!(log.take().is_empty(), "failure retains the armed watchdog");
    }
}

#[test]
fn an_unrepresentable_deadline_returns_the_platform_owner_without_programming_reset() {
    let log = Log::default();
    let clock = VirtualClock::<1>::starting_at(oer_portable_time::Instant::from_micros(u64::MAX));
    let (_owner, error) = DeadlineWatchdog::new(owned(&log), &clock)
        .arm(budget(100))
        .unwrap_err();
    assert_eq!(error, DeadlineError::TimelineExhausted);
    assert!(log.take().is_empty());
}
