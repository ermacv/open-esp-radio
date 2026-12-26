#![no_std]
use core::mem::MaybeUninit;
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterAuthority, Ieee80211Capabilities};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicyError, ArbiterPolicy};

pub fn construct<'id, K: Ieee80211Capabilities>(
    rooms: [&mut MaybeUninit<Arbiter<'id, K>>; 2],
    authority: ArbiterAuthority<'id>,
) -> Result<(), ArbiterPolicyError> {
    let policy = ArbiterPolicy::DEFAULT.checked()?;
    let [first, second] = rooms;
    let (_arbiter, _place, _absence) = Arbiter::place(first, policy, authority);
    let _ = &second;
    #[cfg(ui_reject)]
    let _second = Arbiter::place(second, policy, authority); // ui-error: E0382
    Ok(())
}
