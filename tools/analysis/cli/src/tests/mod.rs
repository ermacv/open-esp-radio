//! The command line run in this process on inputs held in memory, as the
//! `blobray` binary runs it on the host's files ([`HostInputs`]): the
//! arguments are parsed by [`Cli`], the command runs through [`run`] on
//! virtual time, and a failure is rendered by [`rendered_error`].
use super::*;
use std::collections::BTreeMap;

#[allow(
    dead_code,
    reason = "each test module uses its own part of the shared fixtures"
)]
#[path = "../../tests/support/mod.rs"]
mod support;

mod callers;
mod contracts;
mod flags;

/// Inputs held in memory by path: a path that holds none is refused as the
/// host refuses it (`ENOENT`), a pin is refused.
struct Memory(BTreeMap<PathBuf, Vec<u8>>);

impl Inputs for Memory {
    fn resolve(&mut self, Binding { role, location }: Binding) -> Result<Input> {
        match location {
            Location::Path(path) => Ok(Input { role, path }),
            Location::Pin { chip, id } => Err(invalid(&format!(
                "pin {chip}/{id}: no vendor store in memory"
            ))),
        }
    }

    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>> {
        self.0
            .get(path)
            .cloned()
            .ok_or_else(|| io_error(std::io::ErrorKind::NotFound.into()))
    }
}

/// What a run of the command line answered.
struct Output {
    /// The exit status.
    status: u8,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Output {
    fn success(&self) -> bool {
        self.status == 0
    }
}

/// `blobray ARGUMENTS` over `files`, each held at its path.
fn blobray(arguments: &[&str], files: &[(&str, &[u8])]) -> Output {
    match Cli::try_parse_from(std::iter::once("blobray").chain(arguments.iter().copied())) {
        Ok(cli) => answer(cli, files),
        Err(error) => Output {
            status: error.exit_code() as u8,
            stdout: Vec::new(),
            stderr: error.to_string().into_bytes(),
        },
    }
}

/// The parsed command line `cli` run over `files`, each held at its path.
fn answer(cli: Cli, files: &[(&str, &[u8])]) -> Output {
    let mut inputs = Memory(
        files
            .iter()
            .map(|(path, bytes)| (PathBuf::from(path), bytes.to_vec()))
            .collect(),
    );
    let mut stdout = Vec::new();
    let result = run(
        cli.command,
        &mut inputs,
        Answer {
            clock: oer_portable_time_virtual::VirtualClock::<1>::new(),
            format: cli.format,
            sink: &mut stdout,
        },
    );
    match result {
        Ok(status) => Output {
            status: if status == ExitCode::SUCCESS { 0 } else { 1 },
            stdout,
            stderr: Vec::new(),
        },
        Err(error) => Output {
            status: exit_status(error.code),
            stdout,
            stderr: rendered_error(&error, cli.format).into_bytes(),
        },
    }
}
