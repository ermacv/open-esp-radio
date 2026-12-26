//! The arbiter's construction authority.

use oer_protocols_radio_contracts_installation::{PoolPath, Root};

/// An arbiter's unique construction authority.
///
/// The installation's mint builds this component once: no cycle of the
/// gate mints another arbiter or another pair of lease places.
pub struct ArbiterPool;

impl oer_protocols_radio_contracts_installation::PoolSet for ArbiterPool {
    type Pools<'id, Path: PoolPath> = ArbiterAuthority<'id, Path>;
    type End<'id> = ();

    fn build<'id, Path: PoolPath>(
        _builder: oer_protocols_radio_contracts_installation::PoolBuilder<'id, Path>,
    ) -> Self::Pools<'id, Path> {
        ArbiterAuthority {
            brand: core::marker::PhantomData,
        }
    }
}

/// The sole right to construct the arbiter of this installation.
#[derive(Debug)]
#[must_use = "construct the arbiter exactly once"]
pub struct ArbiterAuthority<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    brand: core::marker::PhantomData<AuthorityBrand<'id, Path>>,
}

/// The brand of an installation and its pool path, invariant in both.
type AuthorityBrand<'id, Path> = fn(&'id (), Path) -> (&'id (), Path);
