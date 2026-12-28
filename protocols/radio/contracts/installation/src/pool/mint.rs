//! One issuance of a backend's declared pool set.

use crate::{LocalId, PathIdentity};
use core::marker::PhantomData;
use oer_portable_memory_hand_over::{Grant, Scope, generation};
use oer_portable_memory_placement::pinned;

use super::{Brand, Child, PoolPath, Root};

/// The complete pool layout of one backend installation.
///
/// A backend declares this as its port's `Pools` associated type. Tuples
/// compose layouts; a block implements this trait for its own resource
/// types. The builder is consumed
/// once, so a factory cannot issue another copy of a declared pool.
pub trait PoolSet {
    /// The owned pools, branded by the installation that issued them.
    type Pools<'id, Path: PoolPath>;
    /// The proof that an installation has ended, which its scope gives ([`branded`]): `()` where a
    /// layout leaves nothing in the hardware.
    type End<'id>;

    /// Assemble the complete set from its single construction authority.
    fn build<'id, Path: PoolPath>(builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path>;
}

/// The resources produced by layout `P` for installation `'id`.
pub type Pools<'id, P, Path = Root<crate::LocalId<'id>>> = <P as PoolSet>::Pools<'id, Path>;

/// The one issuance authority for an installation's declared layout `P`.
///
/// It has no individual pool constructors. Consuming it returns the entire
/// set; the backend then moves each pool to its held state or body resources.
///
/// ```compile_fail,E0382
/// use oer_protocols_radio_contracts_installation::{Mint, PoolSet};
/// fn duplicate<'id, P: PoolSet>(mint: Mint<'id, P>) {
///     let _first = mint.into_pools();
///     let _second = mint.into_pools();
/// }
/// ```
///
/// ```
/// use oer_protocols_radio_contracts_installation::{Mint, PoolSet};
/// fn once<'id, P: PoolSet>(mint: Mint<'id, P>) {
///     let _pools = mint.into_pools();
/// }
/// ```
pub struct Mint<'id, P: PoolSet, Id: PathIdentity = LocalId<'id>> {
    brand: Brand<'id>,
    layout: PhantomData<fn() -> P>,
    identity: PhantomData<fn(Id) -> Id>,
}

impl<'id, P: PoolSet, Id: PathIdentity> Mint<'id, P, Id> {
    pub(crate) const fn new() -> Self {
        Self {
            brand: PhantomData,
            layout: PhantomData,
            identity: PhantomData,
        }
    }

    /// Issue the declared pool set exactly once, consuming its authority.
    pub fn into_pools(self) -> P::Pools<'id, Root<Id>> {
        P::build(PoolBuilder {
            brand: self.brand,
            path: PhantomData,
        })
    }
}

/// Run an installation with a fresh brand, one mint of its layout `P` and
/// the brand's one grant (`oer-portable-memory-hand-over`'s [`generation`]), which
/// the installation's circulation of memory consumes. Nothing branded by
/// `'id` can leave the callback. A nested call has its own brand, so its
/// pools cannot be substituted for this installation's. The callback's
/// future is made in its place inside this one and polled there.
///
/// An installation that returns has ended: its callback gives the proof
/// ([`PoolSet::End`]) beside its answer. One that never returns gives none:
///
/// ```
/// use core::convert::Infallible;
/// use oer_protocols_radio_contracts_installation::{PoolSet, branded};
/// async fn for_good<P: PoolSet>() -> Infallible {
///     branded::<P, _>(async |_mint, _grant| core::future::pending().await).await
/// }
/// ```
///
/// ```compile_fail,E0308
/// use oer_protocols_radio_contracts_installation::{PoolSet, branded};
/// async fn left<P: PoolSet>() {
///     branded::<P, _>(async |_mint, _grant| ((), ())).await
/// }
/// ```
pub fn branded<P: PoolSet, R>(
    install: impl for<'id> AsyncFnOnce(Mint<'id, P>, Grant<Scope<'id>>) -> (P::End<'id>, R),
) -> impl core::future::Future<Output = R> {
    generation(async move |grant| {
        pinned!(installed = install(Mint::new(), grant));
        let (_, answer) = installed.await;
        answer
    })
}

/// Single-use authority supplied only to a [`PoolSet`] factory.
///
/// A custom layout expands one tuple of component layouts, then wraps or
/// distributes the returned owners. Only tuple construction inside this
/// crate can divide this authority among its declared components.
///
/// ```compile_fail,E0382
/// use oer_protocols_radio_contracts_installation::{PoolBuilder, PoolSet};
/// fn duplicate<'id, P: PoolSet>(builder: PoolBuilder<'id>) {
///     let _first = builder.into_pools::<P>();
///     let _second = builder.into_pools::<P>();
/// }
/// ```
pub struct PoolBuilder<'id, Path: PoolPath = Root<LocalId<'id>>> {
    brand: Brand<'id>,
    path: PhantomData<fn() -> Path>,
}

impl<'id, Path: PoolPath> PoolBuilder<'id, Path> {
    /// Expand one declared component set, consuming this factory authority.
    pub fn into_pools<P: PoolSet>(self) -> P::Pools<'id, Path> {
        P::build(self)
    }
}

impl PoolSet for () {
    type Pools<'id, Path: PoolPath> = ();
    type End<'id> = ();

    fn build<'id, Path: PoolPath>(_: PoolBuilder<'id, Path>) {}
}

macro_rules! tuple_set {
    ($($index:literal => $part:ident),+) => {
        impl<$($part: PoolSet),+> PoolSet for ($($part,)+) {
            type Pools<'id, Path: PoolPath> = ($($part::Pools<'id, Child<Path, $index>>,)+);
            type End<'id> = ($($part::End<'id>,)+);

            fn build<'id, Path: PoolPath>(builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
                ($($part::build(PoolBuilder { brand: builder.brand, path: PhantomData }),)+)
            }
        }
    };
}

tuple_set!(0 => A);
tuple_set!(0 => A, 1 => B);
tuple_set!(0 => A, 1 => B, 2 => C);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G, 7 => H);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G, 7 => H, 8 => I);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G, 7 => H, 8 => I, 9 => J);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G, 7 => H, 8 => I, 9 => J, 10 => K);
tuple_set!(0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G, 7 => H, 8 => I, 9 => J, 10 => K, 11 => L);
