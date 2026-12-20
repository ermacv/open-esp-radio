//! Behavioral order, readback and error boundaries of the extracted drivers.
use super::Ticking;
use crate::{
    Access,
    drivers::{access_control, clock, cores, entropy, soc},
    wait::{BootBudget, BootDeadline, BootWait, WaitFailure},
};
use core::cell::Cell;
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;
use std::{vec, vec::Vec};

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
