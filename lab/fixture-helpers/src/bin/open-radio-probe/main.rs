//! Finite probe generator. It never reconfigures the managed peer. Its
//! packet socket needs `CAP_NET_RAW`: it runs through the `linux-net`
//! launcher (`lab/linux-net/README.md`).
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]
#[cfg(any(target_os = "linux", test))]
use oer_lab_fixture::probe::frame;
#[cfg(target_os = "linux")]
mod linux;
use oer_lab_fixture::probe::model;

fn main() -> oer_os_process::stub::Role<std::process::ExitCode> {
    oer_os_process::route(probe)
}

fn probe(parent: oer_os_process::Parent) -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    let result = linux::run(parent);
    #[cfg(not(target_os = "linux"))]
    let _ = parent;
    #[cfg(not(target_os = "linux"))]
    let result: Result<(), Box<dyn std::error::Error + Send + Sync>> =
        Err("probe injection requires Linux".into());
    if let Err(error) = result {
        eprintln!("probe helper: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
