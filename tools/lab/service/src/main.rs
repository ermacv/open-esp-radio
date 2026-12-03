//! `oer-tools-lab-service --root REPOSITORY`: the LAB service of this host,
//! as its systemd user unit runs it (`cargo stand install`). REPOSITORY is
//! the clone it was built from: its chip profiles describe the boards.
#![expect(
    clippy::print_stderr,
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

use std::{path::PathBuf, process::ExitCode};

fn main() -> oer_tools_os_process::stub::Role<ExitCode> {
    oer_tools_os_process::route(service)
}

fn service(parent: oer_tools_os_process::Parent) -> ExitCode {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    let root = match arguments.as_slice() {
        [flag, root] if flag == "--root" => PathBuf::from(root),
        _ => {
            eprintln!("usage: oer-tools-lab-service --root REPOSITORY");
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
