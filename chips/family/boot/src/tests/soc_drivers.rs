//! Behavioral order, readback and error boundaries of the extracted drivers.
use super::Ticking;
use crate::{
    Access,
    drivers::{access_control, brownout, clock, cores, entropy, soc},
    wait::{BootBudget, BootDeadline, BootWait, BoundedWait, WaitFailure},
};
use core::cell::{Cell, RefCell};
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;
use std::{rc::Rc, vec, vec::Vec};

fn wait(name: &'static str, micros: u64) -> BootWait {
    BootWait::new(name, Duration::from_micros(micros)).expect("nonzero test bound")
}
fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(10), Duration::from_secs(9)).expect("below watchdog")
}

struct Lp<'a> {
    time: &'a VirtualClock,
    writes: Vec<(u32, Instant)>,
}
impl clock::LpFastRegisters for Lp<'_> {
    type Source = u32;
    fn write_source(&mut self, _: Access<'_>, source: u32) {
        self.writes.push((source, self.time.now()));
    }
}
#[test]
fn lp_fast_writes_once_then_settles() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut registers = Lp {
        time: &time,
        writes: vec![],
    };
    let profile = clock::LpFastProfile {
        source: 1,
        settle: wait("lp-fast-switch", 3),
    };
    let started = time.now();
    assert_eq!(
        clock::select_lp_fast(&mut registers, profile, &deadline),
        Ok(())
    );
    assert_eq!(registers.writes, [(1, started)]);
    // The settle is held after the write.
    assert!(time.now().saturating_duration_since(started) >= Duration::from_micros(3));
}
#[test]
fn lp_fast_deadline_refusal_keeps_the_selector_write() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    time.advance(budget().duration()).expect("exhaust budget");
    let mut registers = Lp {
        time: &time,
        writes: vec![],
    };
    assert_eq!(
        clock::select_lp_fast(
            &mut registers,
            clock::LpFastProfile {
                source: 1,
                settle: wait("lp-fast-switch", 3)
            },
            &deadline
        ),
        Err(WaitFailure::DeadlineExceeded("lp-fast-switch").into())
    );
    assert_eq!(registers.writes.len(), 1);
}

type Log = Rc<RefCell<Vec<&'static str>>>;
fn settings() -> brownout::Settings<u16> {
    brownout::Settings {
        interrupt_wait: 2,
        reset_wait: 1023,
        close_flash: true,
        power_down_rf: true,
        reset_enabled: true,
        system_reset: true,
    }
}
fn brownout_profile() -> brownout::Profile<u16, u8> {
    brownout::Profile {
        settings: settings(),
        threshold: 7,
        threshold_wait: wait("bod-threshold", 1000),
    }
}
struct Detector {
    log: Log,
    observed: brownout::Settings<u16>,
    enabled: bool,
    ignore_enable: bool,
    mode1_software: bool,
    mode1_reset: bool,
}
impl Detector {
    fn new(log: Log) -> Self {
        Self {
            log,
            observed: settings(),
            enabled: false,
            ignore_enable: false,
            mode1_software: true,
            mode1_reset: false,
        }
    }
}
impl brownout::Registers for Detector {
    type Wait = u16;
    fn configure_mode0(&mut self, _: Access<'_>, settings: brownout::Settings<u16>) {
        assert_eq!(settings, crate::tests::soc_drivers::settings());
        self.log.borrow_mut().push("configure");
    }
    fn enable(&mut self, _: Access<'_>) {
        self.log.borrow_mut().push("enable");
        self.enabled = !self.ignore_enable;
    }
    fn mode0(&self, _: Access<'_>) -> brownout::Mode0<u16> {
        self.log.borrow_mut().push("mode0");
        brownout::Mode0 {
            settings: self.observed,
            enabled: self.enabled,
        }
    }
    fn mode1_software(&self, _: Access<'_>) -> bool {
        self.log.borrow_mut().push("mode1-software");
        self.mode1_software
    }
    fn mode1_reset(&self, _: Access<'_>) -> bool {
        self.log.borrow_mut().push("mode1-reset");
        self.mode1_reset
    }
}
/// How the threshold's write goes: each of its two waits ends at its first
/// attempt, at its attempt of that number, or never.
#[derive(Clone, Copy, PartialEq)]
enum Threshold {
    Ends,
    EndsAt(u32),
    NeverEnds,
}
impl Threshold {
    /// Whether the wait's `attempt`th attempt (from one) sees it end.
    fn ends_at(self, attempt: u32) -> bool {
        match self {
            Self::Ends => true,
            Self::EndsAt(at) => attempt >= at,
            Self::NeverEnds => false,
        }
    }
}
/// A bus whose threshold write is two polls under the deadline: the read,
/// then the write.
struct Bus {
    log: Log,
    byte: u8,
    threshold: Threshold,
}
impl crate::analog::FieldBus for Bus {
    type Value = u8;
    type Fault = WaitFailure;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: u8,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), WaitFailure> {
        let (log, threshold, byte) = (&self.log, self.threshold, &mut self.byte);
        let mut attempts = 0;
        let read = wait.poll(|| {
            attempts += 1;
            threshold.ends_at(attempts).then_some(*byte)
        })?;
        let mut attempts = 0;
        wait.poll(|| {
            attempts += 1;
            threshold.ends_at(attempts).then(|| {
                log.borrow_mut().push("threshold");
                *byte = (read & !0b111) | value;
            })
        })
    }
}
fn brownout_model(threshold: Threshold) -> (Detector, Bus, Log) {
    let log = Rc::new(RefCell::new(vec![]));
    (
        Detector::new(log.clone()),
        Bus {
            log: log.clone(),
            byte: 0xf0,
            threshold,
        },
        log,
    )
}
#[test]
fn brownout_finishes_threshold_before_arming_then_samples_the_same_words_in_order() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    let (mut detector, mut bus, log) = brownout_model(Threshold::Ends);
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Ok(())
    );
    assert_eq!(bus.byte, 0xf7, "neighbor analog lanes preserved");
    assert_eq!(
        *log.borrow(),
        [
            "configure",
            "threshold",
            "enable",
            "mode0",
            "mode1-software",
            "mode1-reset"
        ]
    );
}
#[test]
fn brownout_threshold_gives_each_wait_its_own_bound() {
    // Each wait takes 700 of its 1 000 µs, the clock a microsecond a
    // sample: the two together outlast one bound, and the write ends.
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    let (mut detector, mut bus, log) = brownout_model(Threshold::EndsAt(700));
    let started = time.now();
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Ok(())
    );
    assert!(time.now().saturating_duration_since(started) > Duration::from_micros(1_000));
    assert!(log.borrow().contains(&"threshold"));
    // A wait that outlasts its own bound ends there, by name.
    let deadline = BootDeadline::start(&ticking, budget());
    let (mut detector, mut bus, _) = brownout_model(Threshold::EndsAt(1_100));
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Err(brownout::BrownoutFailure::Threshold(WaitFailure::TimedOut(
            "bod-threshold"
        )))
    );
    // Each wait within its own bound, the boot's deadline passed between
    // them: the write ends at the deadline, by the wait's name.
    let deadline = BootDeadline::start(&ticking, budget());
    let left = Duration::from_micros(1_000);
    time.advance(
        budget()
            .duration()
            .checked_sub(left)
            .expect("the budget is longer than a threshold wait"),
    )
    .expect("advance within the budget");
    let (mut detector, mut bus, _) = brownout_model(Threshold::EndsAt(700));
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Err(brownout::BrownoutFailure::Threshold(
            WaitFailure::DeadlineExceeded("bod-threshold")
        ))
    );
    assert!(!detector.enabled);
}

#[test]
fn brownout_event_enable_that_does_not_stick_is_a_readback_failure() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    let (mut detector, mut bus, log) = brownout_model(Threshold::Ends);
    detector.ignore_enable = true;
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Err(brownout::BrownoutFailure::Readback)
    );
    assert!(!detector.enabled);
    assert_eq!(
        log.borrow()
            .iter()
            .filter(|&&event| event == "enable")
            .count(),
        1
    );
}

#[test]
fn brownout_threshold_that_never_ends_times_out_before_event_enable_or_readback() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    let (mut detector, mut bus, log) = brownout_model(Threshold::NeverEnds);
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Err(brownout::BrownoutFailure::Threshold(WaitFailure::TimedOut(
            "bod-threshold"
        )))
    );
    assert!(!detector.enabled);
    assert_eq!(*log.borrow(), ["configure"]);
}
#[test]
fn brownout_common_deadline_is_a_typed_failure() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    time.advance(budget().duration()).expect("exhaust budget");
    let (mut detector, mut bus, _) = brownout_model(Threshold::NeverEnds);
    assert_eq!(
        brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
        Err(brownout::BrownoutFailure::Threshold(
            WaitFailure::DeadlineExceeded("bod-threshold")
        ))
    );
    assert!(!detector.enabled);
}
#[test]
fn brownout_readback_mismatches_keep_the_armed_owner_without_retry_or_fallback() {
    for mismatch in 0..8 {
        let time = VirtualClock::new();
        let ticking = Ticking::new(&time);
        let deadline = BootDeadline::start(&ticking, budget());
        let (mut detector, mut bus, log) = brownout_model(Threshold::Ends);
        match mismatch {
            0 => detector.observed.interrupt_wait = 3,
            1 => detector.observed.reset_wait = 1022,
            2 => detector.observed.close_flash = false,
            3 => detector.observed.power_down_rf = false,
            4 => detector.observed.reset_enabled = false,
            5 => detector.observed.system_reset = false,
            6 => detector.mode1_software = false,
            _ => detector.mode1_reset = true,
        }
        assert_eq!(
            brownout::apply(&mut detector, &mut bus, &brownout_profile(), &deadline),
            Err(brownout::BrownoutFailure::Readback)
        );
        assert!(detector.enabled);
        assert_eq!(
            log.borrow()
                .iter()
                .filter(|&&event| event == "configure")
                .count(),
            1
        );
        assert_eq!(
            log.borrow()
                .iter()
                .filter(|&&event| event == "mode0")
                .count(),
            1
        );
    }
}

#[derive(Debug, PartialEq)]
enum Event {
    Stall(u8),
    Hold(u8),
    Clear(u8),
    Lp,
    Hp,
    Memory,
    BusClock,
    Clock,
    AssertReset,
    ReleaseReset,
    Noise(u8, u8, u16, u16),
    Health(u16),
    Sample,
    Start,
}
struct Soc<'a> {
    log: Vec<Event>,
    time: &'a VirtualClock,
    advance: Cell<bool>,
}
impl cores::Registers for Soc<'_> {
    type Secondary = u8;
    const SECONDARIES: &'static [u8] = &[1, 2];
    fn request_stall(&mut self, _: Access<'_>, hart: u8) {
        self.log.push(Event::Stall(hart));
        if self.advance.replace(false) {
            self.time
                .advance(budget().duration())
                .expect("advance after admission");
        }
    }
    fn hold(&mut self, _: Access<'_>, hart: u8) {
        self.log.push(Event::Hold(hart));
    }
    fn clear_boot_address(&mut self, _: Access<'_>, hart: u8) {
        self.log.push(Event::Clear(hart));
    }
}
impl access_control::Registers for Soc<'_> {
    fn open_lp_filter(&mut self, _: Access<'_>) {
        self.log.push(Event::Lp);
    }
    fn open_hp_filter(&mut self, _: Access<'_>) {
        self.log.push(Event::Hp);
    }
    fn open_memory_filter(&mut self, _: Access<'_>) {
        self.log.push(Event::Memory);
    }
}
impl entropy::Registers for Soc<'_> {
    type Noise = u8;
    type Cutoff = u16;
    fn open_bus_clock(&mut self, _: Access<'_>) {
        self.log.push(Event::BusClock);
    }
    fn open_clock(&mut self, _: Access<'_>) {
        self.log.push(Event::Clock);
    }
    fn assert_reset(&mut self, _: Access<'_>) {
        self.log.push(Event::AssertReset);
    }
    fn release_reset(&mut self, _: Access<'_>) {
        self.log.push(Event::ReleaseReset);
    }
    fn configure_noise(&mut self, _: Access<'_>, p: &entropy::Profile<u8, u16>) {
        self.log.push(Event::Noise(
            p.noise_source,
            p.noise_position,
            p.repetition_cutoff,
            p.adaptive_cutoff,
        ));
    }
    fn configure_health_test(&mut self, _: Access<'_>, samples: u16) {
        self.log.push(Event::Health(samples));
    }
    fn enable_sampling(&mut self, _: Access<'_>) {
        self.log.push(Event::Sample);
    }
    fn start_health_test(&mut self, _: Access<'_>) {
        self.log.push(Event::Start);
    }
}
fn entropy_profile() -> entropy::Profile<u8, u16> {
    entropy::Profile {
        noise_source: 9,
        noise_position: 10,
        repetition_cutoff: 11,
        adaptive_cutoff: 12,
        startup_samples: 100,
    }
}
#[test]
fn soc_contains_every_secondary_opens_filters_then_starts_entropy_without_another_deadline_check() {
    for advance in [false, true] {
        let time = VirtualClock::new();
        let ticking = Ticking::new(&time);
        let deadline = BootDeadline::start(&ticking, budget());
        let mut registers = Soc {
            log: vec![],
            time: &time,
            advance: Cell::new(advance),
        };
        assert_eq!(
            soc::initialize(&mut registers, &entropy_profile(), &deadline),
            Ok(())
        );
        assert_eq!(
            registers.log,
            [
                Event::Stall(1),
                Event::Hold(1),
                Event::Clear(1),
                Event::Stall(2),
                Event::Hold(2),
                Event::Clear(2),
                Event::Lp,
                Event::Hp,
                Event::Memory,
                Event::BusClock,
                Event::Clock,
                Event::AssertReset,
                Event::ReleaseReset,
                Event::Noise(9, 10, 11, 12),
                Event::Health(100),
                Event::Sample,
                Event::Start
            ]
        );
    }
}
#[test]
fn soc_expired_deadline_has_no_register_effects() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline = BootDeadline::start(&ticking, budget());
    time.advance(budget().duration()).expect("exhaust budget");
    let mut registers = Soc {
        log: vec![],
        time: &time,
        advance: Cell::new(false),
    };
    assert_eq!(
        soc::initialize(&mut registers, &entropy_profile(), &deadline),
        Err(soc::SocFailure::Deadline(WaitFailure::DeadlineExceeded(
            "soc-init"
        )))
    );
    assert!(registers.log.is_empty());
}
