use crate::{radio::ieee80211::station_wake::StaTbttScheduleError, system::owner::RadioAccess};

/// The unscheduled outcome is decided from owned software state and does not
/// touch MMIO on the host. Each borrow returns before the owner moves.
#[test]
fn moving_the_radio_owner_preserves_its_runtime_state() {
    fn moved(owner: RadioAccess) -> RadioAccess {
        owner
    }
    let mut owner = RadioAccess::claim_for_host_test();
    for _ in 0..2 {
        assert_eq!(
            owner.station_wake_hal().set_station_tbtt_interval(100),
            Err(StaTbttScheduleError::NotScheduled),
        );
        let _mac = owner.wifi_mac_hal();
        owner = moved(owner);
    }
}
