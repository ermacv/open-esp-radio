#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! The HIL profile service: what a hart does with its time.
//!
//! Each question has a module of its own, with its requests and what an image
//! brings to answer them. An image mounts those it has the part for, beside
//! its scenario's own service, and the keys it reports say which:
//!
//! | Question | Module | By chance or exact |
//! |---|---|---|
//! | which function takes the time | [`sampler`] | shares, by chance |
//!
//! Every request is an observation, answered in the console's step that read
//! it: the host asks while the image runs a command of the case.

pub mod sampler;
