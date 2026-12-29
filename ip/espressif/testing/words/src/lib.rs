//! What the facts of each Espressif unit say of its words, for the register journal of tests: a static a
//! unit, named as its block. A unit's tests cannot read a chip's table (`soc/`), and a unit's crate, which
//! goes into an image, holds nothing of a test's journal: so the tables lie here.
//!
//! A test of a unit with no device behind it is made over `oer_portable_machine_model::OneBlock`; a model of
//! a unit gives its table as [`oer_portable_machine_model::Answers::facts`] of its region.
#![no_std]
#![forbid(unsafe_code)]

include!(concat!(env!("OUT_DIR"), "/words.rs"));
