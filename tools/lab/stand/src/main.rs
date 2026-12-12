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

/// `serve`: the service of this host, as run `RUN` with the chip profiles
/// below `ROOT`. Its systemd unit starts the published run
/// (`stand-tool/current/stand serve`): the run is the name of the
/// directory the executable lies in, its files beside it in `tree`. By
/// hand, `serve --root REPOSITORY` serves a checkout as run `unpublished`.
/// Call it first: it takes the socket systemd handed over before any
/// thread starts.
fn serve(parent: oer_tools_os_process::Parent, arguments: &[OsString]) -> ExitCode {
    let place = match arguments {
        [] => published(),
        [flag, root] if flag == "--root" => Ok((PathBuf::from(root), String::from("unpublished"))),
        _ => Err(String::from("usage: stand serve [--root REPOSITORY]")),
    };
    let (root, run) = match place {
        Ok(place) => place,
        Err(error) => {
            eprintln!("lab-service: {error}");
            return ExitCode::from(2);
        }
    };
    match oer_tools_lab_service::run::serve(parent, root, run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lab-service: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The published run this executable is: its directory's name, and the
/// files in `tree` beside it.
fn published() -> Result<(PathBuf, String), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = executable
        .parent()
        .ok_or("the executable lies in no directory")?;
    let run = directory
        .file_name()
        .ok_or("the executable's directory has no name")?
        .to_string_lossy()
        .into_owned();
    Ok((directory.join("tree"), run))
}
