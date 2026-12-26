#![no_std]
use oer_protocols_ieee80211_core_arbiter::{AbsencePlace, Arbiter, Stay};
use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, SupportedChannel};
use oer_protocols_radio_contracts_installation::{Child, Root};
use oer_portable_time_values::{Duration, Instant};

pub fn absence<'id, K: Ieee80211Capabilities>(
    arbiter: &mut Arbiter<'id, K, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    home: &Stay<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    now: Instant,
    channel: SupportedChannel<K>,
    own: AbsencePlace<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    sibling: AbsencePlace<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 1>>,
) {
    #[cfg(ui_reject)]
    let _answer = arbiter.absence(now, channel, Duration::ZERO, home, sibling); // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _answer = arbiter.absence(now, channel, Duration::ZERO, home, own);
}
