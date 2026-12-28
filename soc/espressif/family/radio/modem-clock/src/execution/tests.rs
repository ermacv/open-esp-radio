use super::*;
use oer_portable_values_bounded::Set;
use std::vec::Vec;

oer_portable_values_bounded::members! {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Dependency {
        Source,
        Analog,
        Gate,
    }
}

oer_portable_values_bounded::members! {
    /// A module that lists every dependency, and one that lists the gate alone.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Module {
        Every,
        Gate,
    }
}

/// The fixture's table.
struct Table;

impl ModemClockTable for Table {
    type Module = Module;
    type Dependency = Dependency;

    fn dependencies(module: Module) -> Set<Dependency> {
        match module {
            Module::Every => Set::all(),
            Module::Gate => Set::of_each([Dependency::Gate]),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Publish,
    Withdraw,
    Open(Dependency),
    Close(Dependency),
}

#[derive(Default)]
struct Port {
    events: Vec<Event>,
}

impl RegisterPort<Dependency> for Port {
    fn publish_power_state(&mut self) {
        self.events.push(Event::Publish);
    }
    fn withdraw_power_state(&mut self) {
        self.events.push(Event::Withdraw);
    }
    fn open(&mut self, dependency: Dependency) {
        self.events.push(Event::Open(dependency));
    }
    fn close(&mut self, dependency: Dependency) {
        self.events.push(Event::Close(dependency));
    }
}

#[test]
fn the_power_state_brackets_every_edge_and_both_ways_go_lowest_device_first() {
    use Dependency::{Analog, Gate, Source};
    let mut clocks = ModemClocks::<Table>::new();
    let mut port = Port::default();
    acquire(&mut clocks, Module::Every, &mut port);
    assert_eq!(
        port.events,
        [
            Event::Publish,
            Event::Open(Source),
            Event::Open(Analog),
            Event::Open(Gate),
        ]
    );
    port.events.clear();
    release(&mut clocks, Module::Every, &mut port);
    assert_eq!(
        port.events,
        [
            Event::Close(Source),
            Event::Close(Analog),
            Event::Close(Gate),
            Event::Withdraw,
        ]
    );
}

#[test]
fn a_second_lister_publishes_nothing_and_performs_no_edge() {
    let mut clocks = ModemClocks::<Table>::new();
    let mut port = Port::default();
    acquire(&mut clocks, Module::Every, &mut port);
    port.events.clear();
    acquire(&mut clocks, Module::Gate, &mut port);
    acquire(&mut clocks, Module::Every, &mut port);
    assert!(port.events.is_empty());
    release(&mut clocks, Module::Gate, &mut port);
    assert!(port.events.is_empty());
    release(&mut clocks, Module::Every, &mut port);
    assert_eq!(port.events.len(), 4);
    assert_eq!(port.events.last(), Some(&Event::Withdraw));
    port.events.clear();
    release(&mut clocks, Module::Every, &mut port);
    assert!(port.events.is_empty(), "a module not held has no edge");
}
