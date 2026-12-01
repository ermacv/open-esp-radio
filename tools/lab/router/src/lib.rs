//! The stand (README.md): the owner's stand file, the OpenWrt lab router
//! that serves the stand's access point, and the SSH that reaches it.
//!
//! Every value of the stand file that is secret (an SSID, the SSH target, an
//! interface name, a passphrase) and every full MAC address stays out of
//! messages, errors and `Debug`.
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
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_in_result,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::get_unwrap,
        reason = "host tool: the rule covers the code an image reaches"
    )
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
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

pub mod fixtures;

pub mod boards;
pub mod credentials;
pub mod hub;
pub mod mac;
pub mod monitor;
pub mod router;
pub mod ssh;
pub mod station;
pub mod station_wpa2;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
