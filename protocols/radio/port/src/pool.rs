//! The parts of one install, issued once.
//!
//! What an installation has one of (a right, a construction authority, its
//! interfaces' slots) its layout names ([`PoolSet`]). The one [`Mint`] that
//! [`branded`] makes for an installation issues the whole layout, branded by
//! the install (`'id`) and by each component's sealed [`PoolPath`]. Tuple
//! factories derive a distinct child path for every component, even when the
//! same component occurs twice or inside a custom nested layout.
//!
//! Consuming [`Mint::into_pools`] issues the whole set once; the factory
//! cannot repeat issuance with the same mint. A layout's own types say what
//! each part is, and are neither `Clone`, `Copy` nor `Default`, so no caller
//! adds one.

use core::marker::PhantomData;

/// The brand of one install.
type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

mod mint;
mod path;
pub use mint::{Mint, PoolBuilder, PoolSet, Pools, branded};
pub use path::{Child, PoolPath, Root};
