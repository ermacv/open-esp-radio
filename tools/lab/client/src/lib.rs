//! A client of the LAB service, the one owner of the stand's leases and
//! hardware: the IPC protocol ([`protocol`]) and the connection a command
//! holds its lease by ([`client`]). `cargo fw`, `cargo hil` and `cargo
//! stand` depend on this crate alone; the service's scheduler and drivers
//! stay out of their builds.
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::get_unwrap,
        clippy::large_types_passed_by_value,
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
    reason = "host tool: the ban covers the code an image reaches"
)]

pub mod client;
pub mod line;
pub mod protocol;
