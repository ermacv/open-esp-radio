//! The path of a role's frames: which functions run for them and in which order, as the
//! runner of the role's program tells it ([`form`]), and the cache of the code that they run
//! through ([`cache`]); which functions of an image these are ([`names`]), and where they are to
//! lie ([`choice`]), and what an image has of it ([`record`]).
//!
//! It knows no chip and no radio: the runner does, and says what of the chip is asked here.

#![forbid(unsafe_code)]

pub mod cache;
pub mod choice;
pub mod form;
pub mod names;
pub mod record;
