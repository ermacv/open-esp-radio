//! Behavioral order, readback and error boundaries of the extracted drivers.
use super::Ticking;
use crate::{
    drivers::{access_control, cores, entropy, soc},
    wait::{BootBudget, BootDeadline, WaitFailure},
};
use core::cell::Cell;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use std::{vec, vec::Vec};

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(10), Duration::from_secs(9)).expect("below watchdog")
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
    End,
    NoSample,
    NoClock,
    NoBusClock,
}
struct Soc<'a> {
    log: Vec<Event>,
    time: &'a VirtualClock,
    advance: Cell<bool>,
}
impl cores::Registers for Soc<'_> {
    type Secondary = u8;
    const SECONDARIES: &'static [u8] = &[1, 2];
    fn request_stall(&mut self, hart: u8) {
        self.log.push(Event::Stall(hart));
        if self.advance.replace(false) {
            self.time
                .advance(budget().duration())
                .expect("advance after admission");
        }
    }
    fn hold(&mut self, hart: u8) {
        self.log.push(Event::Hold(hart));
    }
    fn clear_boot_address(&mut self, hart: u8) {
        self.log.push(Event::Clear(hart));
    }
}
impl access_control::Registers for Soc<'_> {
    fn open_lp_filter(&mut self) {
        self.log.push(Event::Lp);
    }
    fn open_hp_filter(&mut self) {
        self.log.push(Event::Hp);
    }
    fn open_memory_filter(&mut self) {
        self.log.push(Event::Memory);
    }
}
/// The generator's bus clock, open.
struct Opened;
impl entropy::Registers for Soc<'_> {
    type Noise = u8;
    type Cutoff = u16;
    type Open = Opened;
    fn open_bus_clock(&mut self) -> Opened {
        self.log.push(Event::BusClock);
        Opened
    }
    fn open_clock(&mut self, _: &Opened) {
        self.log.push(Event::Clock);
    }
    fn assert_reset(&mut self) {
        self.log.push(Event::AssertReset);
    }
    fn release_reset(&mut self) {
        self.log.push(Event::ReleaseReset);
    }
    fn configure_noise(&mut self, _: &Opened, p: &entropy::Profile<u8, u16>) {
        self.log.push(Event::Noise(
            p.noise_source,
            p.noise_position,
            p.repetition_cutoff,
            p.adaptive_cutoff,
        ));
    }
    fn configure_health_test(&mut self, _: &Opened, samples: u16) {
        self.log.push(Event::Health(samples));
    }
    fn enable_sampling(&mut self, _: &Opened) {
        self.log.push(Event::Sample);
    }
    fn start_health_test(&mut self, _: &Opened) {
        self.log.push(Event::Start);
    }
    fn end_health_tests(&mut self, _: &Opened) {
        self.log.push(Event::End);
    }
    fn disable_sampling(&mut self, _: &Opened) {
        self.log.push(Event::NoSample);
    }
    fn close_clock(&mut self, _: &Opened) {
        self.log.push(Event::NoClock);
    }
    fn close_bus_clock(&mut self, _: Opened) {
        self.log.push(Event::NoBusClock);
    }
}
impl soc::Registers for Soc<'_> {
    type Generator = Self;
    fn generator(&mut self) -> &mut Self {
        self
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
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget());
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
/// The stop ends the tests before it takes what feeds them, and the bus clock, by which the
/// other words are reached, last.
#[test]
fn the_generator_s_stop_ends_its_tests_first_and_its_bus_clock_last() {
    let time = VirtualClock::new();
    let mut registers = Soc {
        log: vec![],
        time: &time,
        advance: Cell::new(false),
    };
    entropy::stop(&mut registers, Opened);
    assert_eq!(
        registers.log,
        [
            Event::End,
            Event::NoSample,
            Event::NoClock,
            Event::NoBusClock
        ]
    );
}
#[test]
fn soc_expired_deadline_has_no_register_effects() {
    let time = VirtualClock::new();
    let ticking = Ticking::new(&time);
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget());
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
