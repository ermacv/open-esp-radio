#![no_std]
use core::mem::MaybeUninit;
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterAuthority, InstanceChannel};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicyError, CheckedArbiterPolicy};

pub fn construct<'id, C: InstanceChannel>(
    rooms: [&mut MaybeUninit<Arbiter<'id, C>>; 2],
    authority: ArbiterAuthority<'id>,
    policy: CheckedArbiterPolicy<C>,
) -> Result<(), ArbiterPolicyError> {
    let [first, second] = rooms;
    let (_arbiter, _places) = Arbiter::place(first, policy, authority);
    let _ = &second;
    #[cfg(ui_reject)]
    let _second = Arbiter::place(second, policy, authority); // ui-error: E0382
    Ok(())
}
