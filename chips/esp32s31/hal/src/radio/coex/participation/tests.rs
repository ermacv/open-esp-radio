use super::*;
use crate::power::radio::WifiMember;

/// A client takes part with its one state, and leaves with it.
#[test]
fn a_client_takes_part_with_its_one_state() {
    let coexisting = CoexAbsent::<WifiMember>::issued().enter();
    let _absent: CoexAbsent<WifiMember> = coexisting.leave();
}
