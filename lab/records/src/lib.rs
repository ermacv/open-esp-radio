//! The records the stand's programs exchange and store, below every one of
//! them: what a lease claims ([`claims`]) and who owns it ([`owner`]), a
//! resource's readiness ([`readiness`]), the board journal's events
//! ([`journal`]), a board's health ([`health`]), the lease history
//! ([`history`], [`preempt`]), boards out of service ([`maintenance`]),
//! the stand's report ([`status`]), the operations of the lab's phone ([`phone`]), of its laptop's radio ([`laptop`]) and the lab router's
//! ([`router`]), a radio of the lab's that joins an access point ([`station`]) and what the router reads of a station's link ([`station_link`]). A
//! record's span of time is a number of its field's unit ([`spans`]), and so is
//! its moment of the wall clock ([`moments`]).
//!
//! A record is a value and its form: its fields, its JSON and its text.
//! Its writer and its readers depend on this crate; it depends on none of
//! them. What a record's writer decides with it (the queue, a journal's
//! file, a driver) stays with the writer.
#![forbid(unsafe_code)]

pub mod claims;
pub mod health;
pub mod history;
pub mod journal;
pub mod laptop;
pub mod maintenance;
pub mod moments;
pub mod owner;
pub mod phone;
pub mod preempt;
pub mod readiness;
pub mod router;
pub mod second_router;
pub mod spans;
pub mod standing;
pub mod station;
pub mod station_link;
pub mod status;
pub mod unknown;
pub mod waiting;
