#![no_std]
use oer_protocols_ieee80211_core_roles_sta::machine::StaRequest;
use oer_protocols_radio_contracts_installation::PoolPath;

// ui-error@+1: one or more lifetime errors were found in this item
pub fn request_for_installation<'a, 'b, Path: PoolPath>(
    local: StaRequest<'a, Path>,
    foreign: StaRequest<'b, Path>,
) -> StaRequest<'a, Path> {
    #[cfg(ui_reject)]
    return foreign; // ui-error: lifetime may not live long enough
    // Neither brand outlives the other: rustc says each.
    // ui-error@-2: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    local
}
