//! Vendor function provenance. A recovered fact cites the vendor function
//! it came from in a `SOURCE` block (`crate::markers::source`, the one recogniser
//! of that grammar, which tidy uses too), and the citation is registered with
//! that function's [`fingerprint`] in the chip's provenance registry
//! ([`registry`]): its check fails when a pinned artifact's function no
//! longer matches its registered fingerprint. [`diff`] compares two
//! revisions of an archive function by function, and `oer-tools-vendor-lineage`
//! pairs functions across revisions by the same fingerprints.

#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_precision_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::float_arithmetic,
    reason = "host tool: the rule covers the code an image reaches"
)]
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

pub mod markers;

pub mod diff;
mod files;
pub mod fingerprint;
pub mod registry;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
