#![no_std]
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicy};
use oer_protocols_ieee80211_contracts_port::{Ieee80211Capabilities, SupportedChannel};
use oer_portable_values_time::Duration;

pub fn construct<'id, K: Ieee80211Capabilities>(
    authority: ArbiterAuthority<'id>,
    channel: SupportedChannel<K>,
) {
    let (_arbiter, _place, _absence) = Arbiter::<K>::new(
        ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(), channel, authority,
    );
    #[cfg(ui_reject)]
    let _second = Arbiter::<K>::new(
        ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(), channel, authority, // ui-error: E0382
    );
}

use oer_protocols_ieee80211_contracts_port::ArbiterAuthority;
