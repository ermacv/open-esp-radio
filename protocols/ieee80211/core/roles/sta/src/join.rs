//! Executor-independent infrastructure-STA Authentication and Association.
//!
//! Wire parsing and response values live in `oer-protocols-ieee80211-wire`. This
//! module owns Authentication/Association state and retry policy as state
//! machines, which the station ([`crate::machine`]) drives.

pub mod association;
pub mod authentication;
pub mod sae;

#[cfg(test)]
pub(crate) mod test_support;
