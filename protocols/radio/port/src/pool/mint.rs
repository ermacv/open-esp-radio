//! One issuance of a backend's declared pool set.

use crate::{LocalId, SlotIdentity};
use core::marker::PhantomData;

use oer_portable_hand_over::{Grant, generation};

use super::{Brand, Child, PoolPath, Root, Slot, index_of};

/// The complete pool layout of one backend installation.
///
/// A backend declares this as its port's `Pools` associated type. Tuples
/// compose slot sets; a block can implement this trait to wrap
/// the resulting tokens in its own resource types. The builder is consumed
/// once, so a factory cannot issue another copy of a declared pool.
pub trait PoolSet {
    /// The owned pools, branded by the installation that issued them.
    type Pools<'id, Path: PoolPath>;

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
/// use oer_protocols_radio_port::{Mint, Slots};
/// enum Keys {}
/// fn duplicate<'id>(mint: Mint<'id, Slots<Keys, 2>>) {
///     let first = mint.into_pools();
///     let second = mint.into_pools();
///     drop((first, second));
/// }
/// ```
///
/// ```
/// use oer_protocols_radio_port::{Mint, Slot, Slots};
/// enum Keys {}
/// fn once<'id>(mint: Mint<'id, Slots<Keys, 2>>) -> [Slot<'id, Slots<Keys, 2>>; 2] {
///     mint.into_pools()
/// }
/// ```
///
/// An entire pool set retains the same invariant installation brand:
///
/// ```compile_fail
/// use oer_protocols_radio_port::{Pools, Slots};
/// enum Keys {}
/// fn foreign<'a: 'b, 'b>(pools: Pools<'a, Slots<Keys, 2>>) -> Pools<'b, Slots<Keys, 2>> {
///     pools
/// }
/// ```
///
/// ```
/// use oer_protocols_radio_port::{Pools, Slots};
/// enum Keys {}
/// fn same<'id>(pools: Pools<'id, Slots<Keys, 2>>) -> Pools<'id, Slots<Keys, 2>> {
///     pools
/// }
/// ```
pub struct Mint<'id, P: PoolSet, Id: SlotIdentity = LocalId<'id>> {
    brand: Brand<'id>,
    layout: PhantomData<fn() -> P>,
    identity: PhantomData<fn(Id) -> Id>,
}

impl<'id, P: PoolSet, Id: SlotIdentity> Mint<'id, P, Id> {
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
/// the brand's one grant (`oer-portable-hand-over`'s [`generation`]), which
/// the installation's circulation of memory consumes. Nothing branded by
/// `'id` can leave the callback. A nested call has its own brand, so its
/// pools cannot be substituted for this installation's. The callback's
/// future is made in its place inside this one and polled there.
pub fn branded<P: PoolSet, R>(
    install: impl for<'id> AsyncFnOnce(Mint<'id, P>, Grant<'id>) -> R,
) -> impl core::future::Future<Output = R> {
    generation(async move |grant| core::pin::pin!(install(Mint::new(), grant)).await)
}

/// Single-use authority supplied only to a [`PoolSet`] factory.
///
/// A custom layout expands one tuple of component layouts, then wraps or
/// distributes the returned owners. Only tuple construction inside this
/// crate can divide this authority among its declared components.
///
/// ```compile_fail,E0382
/// use oer_protocols_radio_port::{PoolBuilder, Slots};
/// enum Keys {}
/// fn duplicate<'id>(builder: PoolBuilder<'id>) {
///     let first = builder.into_pools::<Slots<Keys, 1>>();
///     let second = builder.into_pools::<Slots<Keys, 1>>();
///     drop((first, second));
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

/// A layout of `N` synchronously owned slots of kind `Kind`. Its slots
/// name the layout as their kind (`Slot<'id, Slots<Kind, N>, Path>`).
///
/// Slot indices fit in one byte; larger layouts fail at instantiation:
///
/// ```compile_fail,E0080
/// use oer_protocols_radio_port::{Mint, Slots};
/// fn oversized(mint: Mint<'static, Slots<(), 257>>) {
///     let _ = mint.into_pools();
/// }
/// fn main() { let _: fn(Mint<'static, Slots<(), 257>>) = oversized; }
/// ```
pub struct Slots<Kind, const N: usize>(PhantomData<fn() -> Kind>);

impl<Kind, const N: usize> PoolSet for Slots<Kind, N> {
    type Pools<'id, Path: PoolPath> = [Slot<'id, Self, Path>; N];

    fn build<'id, Path: PoolPath>(builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
        const {
            if N > 256 {
                panic!("a pool holds at most 256 tokens");
            }
        };
        core::array::from_fn(|index| Slot {
            index: index_of(index),
            brand: builder.brand,
            kind: PhantomData,
        })
    }
}

impl PoolSet for () {
    type Pools<'id, Path: PoolPath> = ();

    fn build<'id, Path: PoolPath>(_: PoolBuilder<'id, Path>) {}
}

macro_rules! tuple_set {
    ($($index:literal => $part:ident),+) => {
        impl<$($part: PoolSet),+> PoolSet for ($($part,)+) {
            type Pools<'id, Path: PoolPath> = ($($part::Pools<'id, Child<Path, $index>>,)+);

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
