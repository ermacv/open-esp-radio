use super::RadioHardware;
use crate::radio::hooked::{parts, reference};
use crate::radio::over_journal::kept_log;

/// The split and its reunion, twice round: the root and the share of the reference that come back are
/// what a split takes.
#[test]
fn a_split_reunites_into_what_a_split_takes() {
    let log = kept_log();
    let mut hardware = RadioHardware::compose(parts(log), 0..0);
    let mut reference = reference(log);
    for _ in 0..2 {
        (hardware, reference) = RadioHardware::reunite(hardware.split(reference));
    }
    let _whole = (hardware, reference);
    assert!(log.accesses().is_empty());
}
