#![no_std]
#![forbid(unsafe_code)]

//! Chip-neutral time: the values of a clock's domain.
//!
//! - [`DomainInstant`] is an instant of the clock of domain `D`, an empty
//!   type its owner declares, and [`DomainDuration`] a non-negative span of
//!   that domain. Instants of different domains cannot be compared or
//!   subtracted. The owner validates additional interface, instance or
//!   generation identity.
//! - The image's monotonic clock is the domain [`Monotonic`]: [`Instant`] and
//!   [`Duration`] name its values, the one axis every executor task waits on.
//!   Its ports, the clock that reads it and the timer that waits on it, are
//!   `oer-portable-time-contracts-clock`'s: this crate holds values alone, which a codec, a
//!   dictionary and a core may take.
//! - Raw microseconds of a domain imply no relation to another's: who knows one says it, as a
//!   [`Stamp`] names the [`Generation`] in which it holds.
//! - A free-running counter has no domain of microseconds: what it says is
//!   `oer-portable-values-counter`'s reading and ticks, and [`CounterRate`] alone
//!   makes a time of them.
//!
//! Every domain counts microseconds in `u64`. Spans include every value from
//! zero through `u64::MAX`; [`DomainWindow`] additionally requires a non-zero
//! span and a representable exclusive endpoint. Checked arithmetic returns
//! `None` when a result would leave the representable range, and window construction returns [`WindowError`]. A domain
//! whose instants are deadlines ([`Deadlines`]), the monotonic one first, also has explicit saturation
//! ([`Instant::saturating_add`], [`Instant::saturating_duration_since`],
//! [`Duration::saturating_sub`]); no other domain's arithmetic saturates.

mod domain;
mod generation;
mod rate;

pub use domain::{
    Deadlines, DomainDuration, DomainInstant, DomainWindow, Duration, Instant, Monotonic,
    NonZeroDomainDuration, NonZeroDuration, WindowError,
};
pub use generation::{Generation, GenerationSource, Stamp};
pub use rate::CounterRate;

#[cfg(test)]
mod tests;
