//! The brands of networks, and the right to claim one.

use core::{fmt, marker::PhantomData};

use oer_portable_memory_placement::Right;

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

/// The brand of a program's network, which a static can name: a program's storage
/// lives for ever, and so does its brand. `N` tells its networks apart: it is the
/// right of the program's own ([`Right`]) that the network was given.
///
/// ```compile_fail,E0308
/// use oer_portable_memory_placement::{Next, Program};
/// use oer_protocols_network_core::{Block, ImageNetwork, Pool};
/// type Station = ImageNetwork<Program>;
/// type Access = ImageNetwork<Next<Program>>;
/// fn home<'m>(pool: &mut Pool<'m, Station, 64, 1>, block: Block<'m, Access, 64>) {
///     pool.give(block);
/// }
/// ```
pub struct ImageNetwork<N>(PhantomData<fn(N) -> N>);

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

/// The right to brand `B`'s one pool and the right to its core, which
/// [`claim`](crate::claim) consumes.
///
/// It is made once for its brand and nothing copies it, so a second claim
/// does not compile:
///
/// ```compile_fail,E0382
/// # use oer_protocols_network_core::{BlockStorage, claim, with_local_network};
/// # fn f<'m>(a: &'m mut BlockStorage<'m, 64, 1>, b: &'m mut BlockStorage<'m, 64, 1>) {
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
/// Nothing but the scope, or a right of the program's ([`Self::of`]), makes one:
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

impl<N> NetworkClaim<ImageNetwork<N>> {
    /// The claim of the network that has `right`: a right is one, and so is the
    /// brand it names.
    ///
    /// ```
    /// use oer_portable_memory_placement::{Next, Program, Rights};
    /// use oer_protocols_network_core::{ImageNetwork, NetworkClaim};
    /// fn both(rights: Rights<Program>) {
    ///     let (station, rights) = rights.next();
    ///     let (access, _rest) = rights.next();
    ///     let _station: NetworkClaim<ImageNetwork<Program>> = NetworkClaim::of(station);
    ///     let _access: NetworkClaim<ImageNetwork<Next<Program>>> = NetworkClaim::of(access);
    /// }
    /// ```
    ///
    /// It is used up, so no brand is claimed twice:
    ///
    /// ```compile_fail,E0382
    /// use oer_portable_memory_placement::{Program, Right};
    /// use oer_protocols_network_core::NetworkClaim;
    /// fn twice(right: Right<Program>) {
    ///     let first = NetworkClaim::of(right);
    ///     let second = NetworkClaim::of(right);
    /// }
    /// ```
    pub fn of(right: Right<N>) -> Self {
        drop(right);
        Self { brand: PhantomData }
    }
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
