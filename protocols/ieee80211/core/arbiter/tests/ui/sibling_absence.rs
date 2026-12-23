#![no_std]
use oer_protocols_ieee80211_core_arbiter::{AbsencePlace, Arbiter, ChannelRequest, Lease, NoReservation};
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
use oer_protocols_radio_contracts_installation::{Child, Root};
use oer_portable_time_values::Instant;

pub fn request<'id, K: Ieee80211Capabilities>(
    arbiter: &mut Arbiter<'id, K, NoReservation, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    home: &Lease<'id, K, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    now: Instant,
    request: ChannelRequest<K>,
    own: AbsencePlace<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    sibling: AbsencePlace<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 1>>,
) {
    #[cfg(ui_reject)]
    let _answer = arbiter.request_absence(now, request, home, sibling); // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _answer = arbiter.request_absence(now, request, home, own);
}
