//! Privileged, finite probe generator. It never reconfigures the managed peer.
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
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
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "host tool: the ban covers the code an image reaches"
)]
#[cfg(any(target_os = "linux", test))]
use oer_tools_lab_fixture::probe::frame;
#[cfg(target_os = "linux")]
mod linux;
use oer_tools_lab_fixture::probe::model;

fn main() -> oer_tools_os_process::stub::Role<std::process::ExitCode> {
    oer_tools_os_process::route(probe)
}

fn probe(parent: oer_tools_os_process::Parent) -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    let _software = match oer_tools_lab_fixture::launcher::enter(
        oer_tools_lab_fixture::launcher::LaunchTarget::Probe,
    ) {
        Ok(lease) => lease,
        Err(error) => {
            eprintln!("probe software lease: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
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
