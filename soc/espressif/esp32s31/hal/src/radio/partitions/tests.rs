use super::{RadioHardware, RadioParts, reference_over};
use crate::radio::over_journal::kept_log;

/// The split and its reunion, twice round: the root and the share of the reference that come back are
/// what a split takes.
#[test]
fn a_split_reunites_into_what_a_split_takes() {
    let log = kept_log();
    let mut hardware = RadioHardware::compose(RadioParts::hooked(log), 0..0);
    let mut reference = reference_over(log);
    for _ in 0..2 {
        let mut place = core::mem::MaybeUninit::uninit();
        let (shared, partitions) = hardware.split(&mut place, reference);
        assert_eq!(shared.last_phy_take_down(), None);
        (hardware, reference) = RadioHardware::reunite(shared, partitions);
    }
    let _whole = (hardware, reference);
    assert!(log.accesses().is_empty());
}
