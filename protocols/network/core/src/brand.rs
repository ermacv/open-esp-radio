//! The brands of networks, and the right to claim one.

use core::{fmt, marker::PhantomData};

mod sealed {
    pub trait Sealed {}
}

/// A network's identity, which its blocks, groups, loans and handles carry.
///
/// A generative [`LocalNetwork`] implements it, and an image's numbered
/// [`ImageNetwork`]. A brand is a type marker: naming it is no right to its pool.
pub trait Brand: sealed::Sealed + Copy + Eq + fmt::Debug {}

/// The brand of one [`with_local_network`] scope, invariant in it: a shorter
/// borrow stands for no other scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalNetwork<'n>(PhantomData<fn(&'n ()) -> &'n ()>);

impl sealed::Sealed for LocalNetwork<'_> {}
impl Brand for LocalNetwork<'_> {}

/// The brand of an image's network `N`, which a static can name: an image's
/// storage lives for ever, and so does its brand. The number in the type keeps
/// two networks of one image apart.
///
/// ```compile_fail,E0308
/// use oer_protocols_network_core::{Block, First, ImageNetwork, Next, Pool};
/// type Station = ImageNetwork<First>;
/// type Access = ImageNetwork<Next<First>>;
/// fn home<'m>(pool: &mut Pool<'m, Station, 64, 1>, block: Block<'m, Access, 64>) {
///     pool.give(block);
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageNetwork<N>(PhantomData<fn(N) -> N>);

impl<N> sealed::Sealed for ImageNetwork<N> {}
impl<N: Copy + Eq + fmt::Debug> Brand for ImageNetwork<N> {}

/// The number of an image's first network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct First;

/// The number after `N`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Next<N>(PhantomData<fn(N) -> N>);

/// The rights to the brands of an image's networks from `N` on. Taking one
/// consumes them and leaves those after it, so none is given twice:
///
/// ```compile_fail,E0382
/// use oer_protocols_network_core::{First, ImageNetworks};
/// fn twice(networks: ImageNetworks<First>) {
///     let first = networks.next();
///     let again = networks.next();
/// }
/// ```
///
/// Two of them are of two brands:
///
/// ```
/// use oer_protocols_network_core::{First, ImageNetwork, ImageNetworks, NetworkClaim, Next};
/// fn both(networks: ImageNetworks<First>) {
///     let (station, networks) = networks.next();
///     let (access, _others) = networks.next();
///     let _station: NetworkClaim<ImageNetwork<First>> = station;
///     let _access: NetworkClaim<ImageNetwork<Next<First>>> = access;
/// }
/// ```
#[derive(Debug)]
#[must_use = "it is the image's one right to its networks"]
pub struct ImageNetworks<N>(PhantomData<fn(N) -> N>);

#[cfg(any(test, feature = "test-support"))]
impl ImageNetworks<First> {
    /// As many as a test asks for: no image exists here to have one.
    pub const fn of_a_test() -> Self {
        Self(PhantomData)
    }
}

impl<N: Copy + Eq + fmt::Debug> ImageNetworks<N> {
    /// The right to network `N`, and those to the networks after it.
    pub const fn next(self) -> (NetworkClaim<ImageNetwork<N>>, ImageNetworks<Next<N>>) {
        (
            NetworkClaim { brand: PhantomData },
            ImageNetworks(PhantomData),
        )
    }
}

/// The right to brand `B`'s one pool and the right to its core, which
/// [`claim`](crate::claim) consumes.
///
/// It is made once for its brand and nothing copies it, so a second claim
/// does not compile:
///
/// ```compile_fail,E0382
/// # use oer_protocols_network_core::{BlockPlace, claim, with_local_network};
/// # fn f<'m>(a: &'m mut [BlockPlace<'m, 64>; 1], b: &'m mut [BlockPlace<'m, 64>; 1]) {
/// with_local_network(|right| {
///     let first = claim(right, a);
///     let second = claim(right, b);
/// });
/// # }
/// ```
///
/// ```compile_fail,E0599
/// # use oer_protocols_network_core::with_local_network;
/// with_local_network(|right| {
///     let second = right.clone();
/// });
/// ```
///
/// Nothing but the scope, or an image's [`ImageNetworks`], makes one:
///
/// ```compile_fail,E0451
/// use oer_protocols_network_core::{LocalNetwork, NetworkClaim};
/// fn made<'n>() -> NetworkClaim<LocalNetwork<'n>> {
///     NetworkClaim { brand: core::marker::PhantomData }
/// }
/// ```
#[derive(Debug)]
#[must_use = "the right is the brand's one claim"]
pub struct NetworkClaim<B: Brand> {
    pub(crate) brand: PhantomData<fn(B) -> B>,
}

/// Run `scope` with the right to a brand of its own. The brand lives as long
/// as the scope, and nothing that carries it leaves:
///
/// ```compile_fail
/// # use oer_protocols_network_core::with_local_network;
/// let right = with_local_network(|right| right);
/// ```
pub fn with_local_network<R>(scope: impl for<'n> FnOnce(NetworkClaim<LocalNetwork<'n>>) -> R) -> R {
    scope(NetworkClaim { brand: PhantomData })
}
