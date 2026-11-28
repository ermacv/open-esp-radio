use super::{domain::*, membership::*};
use oer_portable_clock::Clock as _;
use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualClock;
use oer_protocols_radio_coex::RadioClient::*;
use std::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Select,
    Reset,
    Power,
    Release(Clock),
    Restore(u8),
}
struct Power {
    time: VirtualClock,
    log: Vec<(u64, Event)>,
    baseline: u8,
    power_fails: bool,
    restore_fails: bool,
    refs: [bool; 2],
}
impl Power {
    fn new() -> Self {
        Self {
            time: VirtualClock::starting_at(oer_portable_time::Instant::from_micros(0)),
            log: Vec::new(),
            baseline: 7,
            power_fails: false,
            restore_fails: false,
            refs: [false; 2],
        }
    }
    fn record(&mut self, event: Event) {
        self.log.push((self.time.now().as_micros(), event));
        self.time.advance(Duration::from_micros(1)).unwrap();
    }
    fn events(&self) -> Vec<Event> {
        self.log.iter().map(|(_, e)| *e).collect()
    }
}
impl PowerPort for Power {
    type Baseline = u8;
    type RestoreError = u8;
    fn capture(&self) -> u8 {
        self.baseline
    }
    fn restore(&mut self, baseline: u8) -> Result<(), u8> {
        self.record(Event::Restore(baseline));
        if self.restore_fails { Err(9) } else { Ok(()) }
    }
    fn select_wifi_low_power_clock(&mut self) {
        self.record(Event::Select);
    }
    fn release(&mut self, clock: Clock) {
        let index = match clock {
            Clock::AnalogI2c => 0,
            Clock::Pll160m => 1,
        };
        if self.refs[index] {
            self.record(Event::Release(clock));
            self.refs[index] = false;
        }
    }
}
impl PowerEntryPort for Power {
    fn power_up(&mut self) -> Result<(), crate::power::PowerError> {
        self.record(Event::Power);
        self.refs[1] = true;
        if self.power_fails {
            return Err(crate::power::PowerError {
                checkpoint: crate::power::PowerCheckpoint::ModemClockSource,
                expected: true,
                observed: false,
            });
        }
        self.refs[0] = true;
        Ok(())
    }
}
impl WifiPowerPort for Power {
    fn reset_wifi(&mut self) {
        self.record(Event::Reset);
    }
}

#[test]
fn failed_entry_retries_original_baseline_and_commits_reset_only_on_success() {
    let mut port = Power::new();
    let mut state = PowerMembership::default();
    port.power_fails = true;
    assert!(matches!(
        state.enter_wifi(&mut port),
        Err(PowerError::Power(_))
    ));
    assert!(!state.any_client());
    port.baseline = 88;
    port.power_fails = false;
    state.enter_wifi(&mut port).unwrap();
    let before = port.log.clone();
    assert_eq!(state.enter_wifi(&mut port), Err(PowerError::AlreadyEntered));
    assert_eq!(port.log, before);
    state.enter(Bluetooth, &mut port).unwrap();
    state.exit(Wifi, &mut port).unwrap();
    assert!(state.holds(Bluetooth));
    state.exit(Bluetooth, &mut port).unwrap();
    assert_eq!(
        port.events(),
        [
            Event::Select,
            Event::Reset,
            Event::Power,
            Event::Select,
            Event::Reset,
            Event::Power,
            Event::Release(Clock::AnalogI2c),
            Event::Restore(7),
            Event::Release(Clock::Pll160m),
        ]
    );
    assert_eq!(port.time.now().as_micros(), 9);
    state.enter_wifi(&mut port).unwrap();
    assert_eq!(port.events().last(), Some(&Event::Power));
    assert_eq!(
        port.events().iter().filter(|e| **e == Event::Reset).count(),
        2
    );
}
#[test]
fn last_leave_retains_membership_baseline_and_only_unreleased_references() {
    let mut port = Power::new();
    let mut state = PowerMembership::default();
    state.enter(Ieee802154, &mut port).unwrap();
    port.restore_fails = true;
    assert_eq!(
        state.exit(Ieee802154, &mut port),
        Err(PowerError::Restore(9))
    );
    assert!(state.holds(Ieee802154));
    assert_eq!(port.refs, [false, true]);
    port.baseline = 88;
    port.restore_fails = false;
    state.exit(Ieee802154, &mut port).unwrap();
    assert!(!state.any_client());
    assert_eq!(port.refs, [false; 2]);
    assert_eq!(
        port.events()
            .iter()
            .filter(|e| **e == Event::Restore(7))
            .count(),
        2
    );
    assert_eq!(
        port.events()
            .iter()
            .filter(|e| **e == Event::Release(Clock::AnalogI2c))
            .count(),
        1
    );
    state.enter(Ieee802154, &mut port).unwrap();
    state.exit(Ieee802154, &mut port).unwrap();
    assert!(port.events().contains(&Event::Restore(88)));
}

struct LowPower {
    log: Vec<u8>,
    fail_acquire: bool,
    fail_release: bool,
}
impl LowPowerPort for LowPower {
    type Guard = u32;
    type Error = u8;
    fn deselect(&mut self) {
        self.log.push(3);
    }
    fn release(&mut self, guard: u32) -> Result<(), (u32, u8)> {
        self.log.push(4);
        if self.fail_release {
            Err((guard, 8))
        } else {
            Ok(())
        }
    }
}
impl LowPowerAcquirePort for LowPower {
    fn select(&mut self) {
        self.log.push(1);
    }
    fn acquire(&mut self) -> Result<u32, u8> {
        self.log.push(2);
        if self.fail_acquire { Err(9) } else { Ok(17) }
    }
}
#[test]
fn low_power_refusals_preserve_selector_order_and_the_exact_guard() {
    let mut held = None;
    let mut port = LowPower {
        log: Vec::new(),
        fail_acquire: true,
        fail_release: false,
    };
    assert_eq!(
        deselect_low_power(&mut held, &mut port),
        Err(LowPowerError::NotSelected)
    );
    assert_eq!(
        select_low_power(&mut held, &mut port),
        Err(LowPowerError::Platform(9))
    );
    assert_eq!(held, None);
    port.fail_acquire = false;
    select_low_power(&mut held, &mut port).unwrap();
    assert_eq!(
        select_low_power(&mut held, &mut port),
        Err(LowPowerError::AlreadySelected)
    );
    port.fail_release = true;
    assert_eq!(
        deselect_low_power(&mut held, &mut port),
        Err(LowPowerError::Platform(8))
    );
    assert_eq!(held, Some(17));
    port.fail_release = false;
    deselect_low_power(&mut held, &mut port).unwrap();
    assert_eq!(held, None);
    assert_eq!(port.log, [1, 2, 1, 2, 3, 4, 3, 4]);
}
