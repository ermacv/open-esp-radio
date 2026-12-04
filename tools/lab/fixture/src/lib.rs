//! The Linux fixture contract of the HIL stand: provisioning of the fixture
//! software and the requests and reports of its finite helpers.
//!
//! The privileged `open-radio-fixture-install` program and the fixed
//! launchers (`tools/lab/fixture-install`) install and admit the software; the
//! unprivileged runner plans and prepares through the same library, and
//! parses the requests and reports of `open-radio-probe`
//! (`tools/lab/fixture-helpers`) with the same types. The programs
//! are packages without a library.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::string_slice,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::panic_in_result_fn,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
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
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

mod admission;
pub mod hostapd;
pub mod launcher;
mod model;
pub mod network_client;
pub mod operator;
mod prepare;
#[cfg(target_os = "linux")]
pub mod probe;
mod transaction;
pub mod udhcpc;

pub use admission::{OperationalLease, admit_system};
pub use model::{
    Artifact, ArtifactRole, ArtifactState, Bundle, InstallPlan, InstallResult, InstallState,
    Provider, SourceIdentity,
};
pub use prepare::{build_plan, prepare};
pub use transaction::{ExistingInstallation, apply_system, inspect_system};

pub const INSTALLER_BINARY: &str = "open-radio-fixture-install";
pub const BUNDLE_SCHEMA: u32 = 3;
pub const RECEIPT_SCHEMA: u32 = 1;

/// The stand resource a lease claims `provider`'s installed software by.
pub fn resource(provider: Provider) -> String {
    format!("fixture-software:{}", provider.as_str())
}

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(test)]
mod tests;
