use super::{RadioHardware, host_place, host_reference};

/// The split and its reunion, twice round: the root and the share of the reference that come back are
/// what a split takes.
#[test]
fn a_split_reunites_into_what_a_split_takes() {
    let (mut hardware, mut reference) = (RadioHardware::for_host_test(), host_reference());
    for _ in 0..2 {
        let (shared, partitions) = hardware.split(host_place(), reference);
        assert_eq!(shared.last_phy_take_down(), None);
        (hardware, reference) = RadioHardware::reunite(shared, partitions);
    }
    let _whole = (hardware, reference);
}
