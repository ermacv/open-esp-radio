use super::*;
use crate::{DependencyIndex, DependencySet, ModemClockModule, ModuleIndex};
use std::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Dependency {
    Source,
    Analog,
    Gate,
}

impl ModemClockDependency for Dependency {
    const LOW_BIT_FIRST: &'static [Self] = &[Self::Source, Self::Analog, Self::Gate];
    fn index(self) -> DependencyIndex {
        match self {
            Self::Source => DependencyIndex::constant::<0>(),
            Self::Analog => DependencyIndex::constant::<1>(),
            Self::Gate => DependencyIndex::constant::<2>(),
        }
    }
}

/// A module that lists every dependency, and one that lists the gate alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Module {
    Every,
    Gate,
}

impl ModemClockModule for Module {
    type Dependency = Dependency;
    const ALL: &'static [Self] = &[Self::Every, Self::Gate];
    fn index(self) -> ModuleIndex {
        match self {
            Self::Every => ModuleIndex::constant::<0>(),
            Self::Gate => ModuleIndex::constant::<1>(),
        }
    }
    fn dependencies(self) -> DependencySet<Dependency> {
        match self {
            Self::Every => DependencySet::of(Dependency::LOW_BIT_FIRST),
            Self::Gate => DependencySet::of(&[Dependency::Gate]),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Prepare,
    Withdraw(u8),
    Acquire(u8),
    Enable(u8),
    Disable(u8),
    Release(u8),
}

#[derive(Default)]
struct Port {
    events: Vec<Event>,
}

impl RegisterPort<Dependency> for Port {
    type Device = u8;
    type Clock = u8;
    type PowerState = u8;
    fn action(dependency: Dependency) -> Action<u8, u8> {
        match dependency {
            Dependency::Source => Action::Source {
                clock: 0,
                device: 0,
            },
            Dependency::Analog => Action::Platform(1),
            Dependency::Gate => Action::Device(1),
        }
    }
    fn publish_power_state(&mut self) -> u8 {
        self.events.push(Event::Prepare);
        3
    }
    fn withdraw_power_state(&mut self, found: u8) {
        self.events.push(Event::Withdraw(found));
    }
    fn enable_device(&mut self, device: u8) {
        self.events.push(Event::Enable(device));
    }
    fn disable_device(&mut self, device: u8) {
        self.events.push(Event::Disable(device));
    }
    fn acquire_clock(&mut self, clock: u8) {
        self.events.push(Event::Acquire(clock));
    }
    fn release_clock(&mut self, clock: u8) {
        self.events.push(Event::Release(clock));
    }
}

#[test]
fn upstream_brackets_its_device_in_both_directions_in_order() {
    let mut clocks = ModemClocks::new();
    let mut port = Port::default();
    acquire(&mut clocks, Module::Every, &mut port);
    assert_eq!(
        port.events,
        [
            Event::Prepare,
            Event::Acquire(0),
            Event::Enable(0),
            Event::Acquire(1),
            Event::Enable(1)
        ]
    );
    port.events.clear();
    release(&mut clocks, Module::Every, &mut port);
    assert_eq!(
        port.events,
        [
            Event::Disable(0),
            Event::Release(0),
            Event::Release(1),
            Event::Disable(1),
            Event::Withdraw(3)
        ]
    );
}

#[test]
fn a_second_lister_publishes_nothing_and_performs_no_edge() {
    let mut clocks = ModemClocks::new();
    let mut port = Port::default();
    acquire(&mut clocks, Module::Every, &mut port);
    port.events.clear();
    acquire(&mut clocks, Module::Gate, &mut port);
    acquire(&mut clocks, Module::Every, &mut port);
    assert!(port.events.is_empty());
    release(&mut clocks, Module::Gate, &mut port);
    assert!(port.events.is_empty());
    release(&mut clocks, Module::Every, &mut port);
    assert_eq!(port.events.len(), 5);
    assert_eq!(port.events.last(), Some(&Event::Withdraw(3)));
    port.events.clear();
    release(&mut clocks, Module::Every, &mut port);
    assert!(port.events.is_empty(), "a module not held has no edge");
}
