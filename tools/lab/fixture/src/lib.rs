//! The Linux fixture contract of the HIL stand: where the `linux-net`
//! helper and its state are, the pinned builds of its daemons, and the
//! requests and reports of its finite helpers.
//!
//! The helpers `open-radio-net-client` and `open-radio-probe`
//! (`tools/lab/fixture-helpers`) parse and answer with the same types as
//! their callers. The helper and its programs run from the checkout under
//! the operator (`tools/lab/linux-net/README.md`).
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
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
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

pub mod hostapd;
pub mod linux_net;
mod model;
pub mod network_client;
#[cfg(target_os = "linux")]
pub mod probe;
pub mod udhcpc;

pub use model::Provider;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
