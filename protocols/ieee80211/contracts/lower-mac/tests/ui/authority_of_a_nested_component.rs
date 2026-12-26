#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterAuthority, ArbiterPool};
use oer_protocols_radio_contracts_installation::{Child, LocalId, Mint, PoolBuilder, PoolPath, PoolSet, Pools, Root};
// A custom factory keeps the paths: a nested component is not the outer one.
pub struct Wrapped;

impl PoolSet for Wrapped {
    type Pools<'id, Path: PoolPath> = Pools<'id, (ArbiterPool, (ArbiterPool,)), Path>;
    type End<'id> = ();
    fn build<'id, Path: PoolPath>(builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
        builder.into_pools::<(ArbiterPool, (ArbiterPool,))>()
    }
}

pub fn select<'id>(
    mint: Mint<'id, Wrapped>,
) -> ArbiterAuthority<'id, Child<Root<LocalId<'id>>, 0>> {
    let (first, (nested,)) = mint.into_pools();
    let _ = (&first, &nested);
    #[cfg(ui_reject)]
    return nested; // ui-error: E0308
    #[cfg(not(ui_reject))]
    first
}
