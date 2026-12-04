//! One function identity across binaries. A function's [`fingerprint`] is
//! its relocation-normalized code; [`correspond`] pairs the functions of two
//! revisions or builds by name, body, call graph, similarity and
//! neighbourhood, by choice only at its similarity prefilter's cut, and
//! names the candidates of every function it leaves unpaired.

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

pub mod correspond;
pub mod fingerprint;
