use super::{RadioHardware, host_place, host_reference};
use crate::radio::domain::RadioDomain;

/// Begin one registration in `shared`.
fn register(shared: &mut RadioDomain) -> crate::system::owner::PhyRegistrationEpoch {
    shared.begin_registration_for_host_test().epoch()
}

#[test]
fn a_split_reunites_and_retires_the_registration() {
    let (mut shared, partitions) =
        RadioHardware::for_host_test().split(host_place(), host_reference());
    let first = register(&mut shared);
    let second = register(&mut shared);
    assert_ne!(first, second);
    let (hardware, reference) = RadioHardware::reunite(shared, partitions);

    // Returning to the neutral root retires the registration.
    let (mut shared, _partitions) = hardware.split(host_place(), reference);
    {
        let radio = &mut shared;
        assert_eq!(radio.registration_epoch(), None);
    }
    let third = register(&mut shared);
    assert!(third != first && third != second);
}
