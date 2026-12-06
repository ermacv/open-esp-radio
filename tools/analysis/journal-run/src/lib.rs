//! A function of a linked image run on a bus onto a journal, and two
//! journals compared.
//!
//! - [`image`]: an image laid out from an ELF by its sections, with an
//!   archive linked over it ([`link`]) laid out the same way;
//! - [`run`]: a function of it run by the evaluator with its arguments,
//!   its device accesses on a journal over the caller's models, a call the
//!   caller names taken as a hold;
//! - [`planes`]: a run's record viewed in two planes, the accesses and what
//!   the code asks of time, and two views compared;
//! - [`report`]: the two planes of two views printed, each side under the
//!   label its caller gives.
//!
//! What is run, against what and on which models is the caller's.

#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::unreachable,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub mod image;
pub mod link;
pub mod planes;
pub mod report;
pub mod run;
