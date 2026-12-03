//! The records the stand's programs exchange and store, below every one of
//! them: what a lease claims ([`claims`]) and who owns it ([`owner`]), a
//! resource's readiness ([`readiness`]), the board journal's events
//! ([`journal`]), a board's health ([`health`]), the lease history
//! ([`history`], [`preempt`]), boards out of service ([`maintenance`]),
//! the stand's report ([`status`]), and the lab router's operations
//! ([`router`]) and what it reads of a station's link ([`station_link`]).
//!
//! A record is a value and its form: its fields, its JSON and its text.
//! Its writer and its readers depend on this crate; it depends on none of
//! them. What a record's writer decides with it (the queue, a journal's
//! file, a driver) stays with the writer.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::use_debug,
        clippy::get_unwrap,
        clippy::large_types_passed_by_value,
        clippy::float_arithmetic,
        clippy::cast_precision_loss,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub mod claims;
pub mod health;
pub mod history;
pub mod journal;
pub mod maintenance;
pub mod owner;
pub mod preempt;
pub mod readiness;
pub mod router;
pub mod station_link;
pub mod status;
pub mod unknown;
