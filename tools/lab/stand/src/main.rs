//! `cargo stand`'s one executable. Its first argument `serve` runs the LAB
//! service (`oer-tools-lab-service`), as its systemd user unit starts it;
//! any other runs the client commands (`oer-tools-lab-cli`), which reach
//! the service through its protocol only. The two meet here alone, so the
//! client library never builds against the service: the dependency rule
//! `tools/test/layers/tests/lab_service_boundary.rs` names this package as
//! its one exception.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]

use std::{ffi::OsString, path::PathBuf, process::ExitCode};

fn main() -> oer_tools_os_process::stub::Role<ExitCode> {
    oer_tools_os_process::route(entry)
}

fn entry(parent: oer_tools_os_process::Parent) -> ExitCode {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    match arguments.split_first() {
        Some((first, rest)) if first == "serve" => serve(parent, rest),
        _ => oer_tools_lab_cli::stand(parent),
    }
}

/// `serve --root REPOSITORY`: the service of this host, with the chip
/// profiles of REPOSITORY. Call it first: it takes the socket systemd
/// handed over before any thread starts.
fn serve(parent: oer_tools_os_process::Parent, arguments: &[OsString]) -> ExitCode {
    let root = match arguments {
        [flag, root] if flag == "--root" => PathBuf::from(root),
        _ => {
            eprintln!("usage: stand serve --root REPOSITORY");
            return ExitCode::from(2);
        }
    };
    match oer_tools_lab_service::run::serve(parent, root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lab-service: {error}");
            ExitCode::FAILURE
        }
    }
}
