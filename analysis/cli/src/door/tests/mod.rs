//! The command line run in this process on inputs held in memory, as the
//! `blobray` binaries run it on the host's files: the
//! arguments are parsed by [`Cli`], the command runs through [`run`], and
//! a failure is rendered by [`rendered_error`].
use super::*;
use std::collections::BTreeMap;

#[expect(
    dead_code,
    reason = "each test module uses its own part of the shared fixtures"
)]
#[path = "../../../tests/support/mod.rs"]
mod support;

mod callers;
mod contracts;
mod flags;
mod sets;

/// Inputs held in memory by path: a path that holds none is refused as the
/// host refuses it (`ENOENT`). A role among its bound ones is read by the set
/// its binding names, as a pinned artifact's record names one.
struct Memory {
    files: BTreeMap<PathBuf, Vec<u8>>,
    bound: BTreeMap<String, String>,
}

impl Inputs<PathBinding> for Memory {
    fn resolve(&mut self, PathBinding { role, path }: PathBinding) -> Result<Input> {
        Ok(Input {
            isa: self.bound.get(&role).cloned(),
            role,
            path,
        })
    }
}

impl Files for Memory {
    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>> {
        self.files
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
    match Cli::<PathBinding>::try_parse_from(
        std::iter::once("blobray").chain(arguments.iter().copied()),
    ) {
        Ok(cli) => answer_bound(cli, files, &[]),
        Err(error) => Output {
            status: error.exit_code() as u8,
            stdout: Vec::new(),
            stderr: error.to_string().into_bytes(),
        },
    }
}

/// The parsed command line `cli` run over `files`, each held at its path.
fn answer(cli: Cli<PathBinding>, files: &[(&str, &[u8])]) -> Output {
    answer_bound(cli, files, &[])
}

/// `blobray ARGUMENTS` over `files`, the input of each role of `bound` read
/// by the set its binding names.
fn blobray_bound(arguments: &[&str], files: &[(&str, &[u8])], bound: &[(&str, &str)]) -> Output {
    let cli = Cli::<PathBinding>::try_parse_from(
        std::iter::once("blobray").chain(arguments.iter().copied()),
    )
    .expect("the command line parses");
    answer_bound(cli, files, bound)
}

/// [`answer`] with the roles of `bound` read by the set their binding names.
fn answer_bound(cli: Cli<PathBinding>, files: &[(&str, &[u8])], bound: &[(&str, &str)]) -> Output {
    let mut inputs = Memory {
        files: files
            .iter()
            .map(|(path, bytes)| (PathBuf::from(path), bytes.to_vec()))
            .collect(),
        bound: bound
            .iter()
            .map(|(role, isa)| ((*role).to_owned(), (*isa).to_owned()))
            .collect(),
    };
    let mut stdout = Vec::new();
    let result = run(
        cli.command,
        &mut inputs,
        Answer {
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
