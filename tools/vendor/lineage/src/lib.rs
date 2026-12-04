//! Recover vendor function names across obfuscated archive revisions.
//!
//! An early vendor archive can carry source function names that later
//! revisions replace with generated tokens. [`lineage::trace`] pairs the
//! functions of every adjacent revision pair
//! ([`oer_tools_analysis_function_identity::correspond`]) and carries each
//! source name forward to the final revision, retaining the evidence of every
//! step. A function without a complete chain keeps no recovered name.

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

pub mod archive;
pub mod lineage;
