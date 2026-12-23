#![no_std]
use oer_protocols_ieee80211_core_arbiter::{Arbiter, PendingRetune};
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;

pub fn complete<'id, K: Ieee80211Capabilities>(
    arbiter: &mut Arbiter<'id, K>,
    pending: PendingRetune<'id, K>,
) {
    arbiter.retuned(pending);
    #[cfg(ui_reject)]
    arbiter.retuned(pending); // ui-error: E0382
}
