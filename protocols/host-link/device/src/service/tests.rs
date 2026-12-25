use oer_protocols_host_link_wire::base::Base;
use oer_protocols_host_link_wire::{Key, Message as _, Service as _};

use crate::test_messages::{Probe, ProbeArmed, Retrigger, Switch, Trigger, Triggered};

crate::service! {
    enum Mounted (observer = MountedObserver, commands = MountedCommand) {
        Probe(Probe) => observe probe,
        Again(Retrigger) => observe again,
    }
}

crate::service! {
    enum Sharing (observer = SharingObserver, commands = SharingCommand) {
        Reset(Trigger) => observe reset,
    }
}

crate::image_keys! {
    MOUNTED = [Mounted, Sharing]
}

#[test]
fn a_service_reports_its_endpoints_and_their_responses() {
    assert_eq!(
        Mounted::KEYS,
        [Probe::KEY, ProbeArmed::KEY, Retrigger::KEY, Triggered::KEY]
    );
    assert_eq!(Mounted::REQUESTS, [Probe::KEY, Retrigger::KEY]);
}

#[test]
fn a_program_reports_what_the_link_serves_and_each_shared_key_once() {
    let mut expected: Vec<Key> = Base::KEYS.to_vec();
    expected.extend([
        Probe::KEY,
        ProbeArmed::KEY,
        Retrigger::KEY,
        Trigger::KEY,
        Triggered::KEY,
    ]);
    expected.sort();
    assert_eq!(MOUNTED.keys(), expected.as_slice());
    assert!(!MOUNTED.contains(Switch::KEY));
}
