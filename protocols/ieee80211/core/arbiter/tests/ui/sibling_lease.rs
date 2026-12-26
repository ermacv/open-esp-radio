#![no_std]
use oer_protocols_ieee80211_core_arbiter::{Arbiter, Stay};
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
use oer_protocols_radio_contracts_installation::{Child, Root};

pub fn leave<'id, K: Ieee80211Capabilities>(
    arbiter: &mut Arbiter<'id, K, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    own: Stay<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 0>>,
    sibling: Stay<'id, Child<Root<oer_protocols_radio_contracts_installation::LocalId<'id>>, 1>>,
) {
    #[cfg(ui_reject)]
    arbiter.leave(sibling); // ui-error: E0308
    #[cfg(not(ui_reject))]
    arbiter.leave(own);
}
