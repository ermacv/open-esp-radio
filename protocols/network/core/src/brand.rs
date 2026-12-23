//! The brands of networks, and the right to claim one.

use core::{fmt, marker::PhantomData};

mod sealed {
    pub trait Sealed {}
}

/// A network's identity, which its blocks, groups, loans and handles carry.
///
/// A generative [`LocalNetwork`] implements it, and an image's
/// [`ImageNetwork`]. A brand is a type marker: naming it is no right to its pool.
pub trait Brand: sealed::Sealed + Copy + Eq + fmt::Debug {}

/// The brand of one [`with_local_network`] scope, invariant in it: a shorter
/// borrow stands for no other scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalNetwork<'n>(PhantomData<fn(&'n ()) -> &'n ()>);

impl sealed::Sealed for LocalNetwork<'_> {}
impl Brand for LocalNetwork<'_> {}

/// A type of which a program makes one value at most.
///
/// Its own crate says so by this impl, and no other crate may: an image's entry
/// for the value it makes where it takes the chip. So the promise lies at the
/// type's home, and whoever holds the value holds the image's one right.
///
/// ```compile_fail,E0117
/// impl oer_protocols_network_core::Once for u32 {}
/// ```
pub trait Once {}

/// The brand of an image's network, which a static can name: an image's storage
/// lives for ever, and so does its brand. `N` tells the image's networks apart:
/// the type of the image's one right for the first, [`Next`] for each after it.
///
/// ```compile_fail,E0308
/// use oer_protocols_network_core::{Block, ImageNetwork, Next, Pool};
/// type Station<R> = ImageNetwork<R>;
/// type Access<R> = ImageNetwork<Next<R>>;
/// fn home<'m, R>(pool: &mut Pool<'m, Station<R>, 64, 1>, block: Block<'m, Access<R>, 64>) {
///     pool.give(block);
/// }
/// ```
pub struct ImageNetwork<N>(PhantomData<fn(N) -> N>);

/// The network after `N`.
pub struct Next<N>(PhantomData<fn(N) -> N>);

impl<N> Clone for ImageNetwork<N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<N> Copy for ImageNetwork<N> {}

impl<N> PartialEq for ImageNetwork<N> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<N> Eq for ImageNetwork<N> {}

impl<N> fmt::Debug for ImageNetwork<N> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ImageNetwork")
    }
}

impl<N> sealed::Sealed for ImageNetwork<N> {}
impl<N> Brand for ImageNetwork<N> {}

/// The rights to the brands of an image's networks from `N` on. The image's one
/// right makes them, and each network's right leaves those after it, so none is
/// given twice:
///
/// ```compile_fail,E0382
/// use oer_protocols_network_core::ImageNetworks;
/// fn twice<R>(networks: ImageNetworks<R>) {
///     let first = networks.next();
///     let again = networks.next();
/// }
/// ```
///
/// Two of them are of two brands:
///
/// ```
/// use oer_protocols_network_core::{ImageNetwork, ImageNetworks, NetworkClaim, Next, Once};
/// fn both<R: Once>(image: R) {
///     let networks = ImageNetworks::of(image);
///     let (station, networks) = networks.next();
///     let (access, _others) = networks.next();
///     let _station: NetworkClaim<ImageNetwork<R>> = station;
///     let _access: NetworkClaim<ImageNetwork<Next<R>>> = access;
/// }
/// ```
///
/// Any value will not do:
///
/// ```compile_fail,E0277
/// let _networks = oer_protocols_network_core::ImageNetworks::of(());
/// ```
#[must_use = "it is the image's one right to its networks"]
pub struct ImageNetworks<N>(PhantomData<fn(N) -> N>);

impl<R: Once> ImageNetworks<R> {
    /// All the networks of the image that has `right`.
    pub fn of(right: R) -> Self {
        drop(right);
        Self(PhantomData)
    }
}

impl<N> ImageNetworks<N> {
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
