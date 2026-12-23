#![no_std]
#![forbid(unsafe_code)]

//! Typed events and the observer an owner reports them to.
//!
//! An [`Event`] has a domain, an id in it, a channel and a two-word encoding:
//! what the target that emits it and the host that decodes it agree on. An
//! owner reports events through [`observe!`] to an [`Observer`], by default
//! [`Noop`]; without `cfg(oer_trace)` an observation point leaves no code.
//! What an event becomes is its observer's: the record a trace keeps is
//! `oer-portable-records-trace`'s.

mod event;
mod observe;

pub use event::{Channel, Domain, Event, InvalidChannel, Kind};
pub use observe::{Noop, Observer};

#[cfg(test)]
mod tests;
