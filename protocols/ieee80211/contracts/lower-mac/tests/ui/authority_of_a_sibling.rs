#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterAuthority, ArbiterPool};
use oer_protocols_radio_contracts_installation::{Child, LocalId, Mint, Root};
// The same component twice in a layout is two components.
pub fn select<'id>(
    mint: Mint<'id, (ArbiterPool, ArbiterPool)>,
) -> ArbiterAuthority<'id, Child<Root<LocalId<'id>>, 0>> {
    let (first, second) = mint.into_pools();
    let _ = (&first, &second);
    #[cfg(ui_reject)]
    return second; // ui-error: E0308
    #[cfg(not(ui_reject))]
    first
}
