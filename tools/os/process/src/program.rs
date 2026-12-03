//! A program to start through this crate: what `std`'s `Command` holds, as
//! values the crate can read. A `Command`'s standard streams and its
//! cleared environment cannot be read back from it, and the stub that
//! starts the child must be told every one of them.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
};

/// A standard stream of the child.
#[derive(Debug)]
pub enum Stream {
    /// The tool's own stream.
    Inherit,
    /// `/dev/null`.
    Null,
    /// A pipe whose other end the owner gets ([`crate::owned::Child`]'s
    /// `stdin`, `stdout`, `stderr`).
    Piped,
    /// This descriptor; the program keeps it, and the child gets a copy.
    Descriptor(OwnedFd),
}

impl Stream {
    pub fn inherit() -> Self {
        Self::Inherit
    }

    pub fn null() -> Self {
        Self::Null
    }

    pub fn piped() -> Self {
        Self::Piped
    }
}

impl From<OwnedFd> for Stream {
    fn from(descriptor: OwnedFd) -> Self {
        Self::Descriptor(descriptor)
    }
}

impl From<File> for Stream {
    fn from(file: File) -> Self {
        Self::Descriptor(file.into())
    }
}

/// The environment a child starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Base {
    /// The tool's, with the program's changes.
    Inherited,
    /// None but the program's own variables.
    Cleared,
}

/// Whether the child may write a core dump.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoreDumps {
    /// As the tool's limit allows.
    Allowed,
    /// None: its core-file size limit is zero.
    None,
}

/// A program with its arguments, environment, directory, standard streams
/// and the descriptors it is handed. Every program starts as the leader of
/// a process group of its own; its operation context is cleared unless the
/// caller attaches one ([`crate::Context::attach`]).
#[derive(Debug)]
pub struct Program {
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
    pub(crate) base: Base,
    /// The variables set (`Some`) or removed (`None`) on the base.
    pub(crate) vars: BTreeMap<OsString, Option<OsString>>,
    pub(crate) current_dir: Option<PathBuf>,
    pub(crate) stdin: Stream,
    pub(crate) stdout: Stream,
    pub(crate) stderr: Stream,
    pub(crate) core_dumps: CoreDumps,
    /// Descriptors the child gets at the same numbers.
    pub(crate) handed_over: Vec<OwnedFd>,
}

impl Program {
    /// `program`, found as `std`'s `Command` finds it, with the tool's
    /// streams and environment, the operation context removed.
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        let mut vars = BTreeMap::new();
        vars.insert(OsString::from(crate::context::ENV), None);
        Self {
            program: program.as_ref().to_owned(),
            args: Vec::new(),
            base: Base::Inherited,
            vars,
            current_dir: None,
            stdin: Stream::Inherit,
            stdout: Stream::Inherit,
            stderr: Stream::Inherit,
            core_dumps: CoreDumps::Allowed,
            handed_over: Vec::new(),
        }
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.vars
            .insert(key.as_ref().to_owned(), Some(value.as_ref().to_owned()));
        self
    }

    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        for (key, value) in vars {
            self.env(key, value);
        }
        self
    }

    pub fn env_remove(&mut self, key: impl AsRef<OsStr>) -> &mut Self {
        self.vars.insert(key.as_ref().to_owned(), None);
        self
    }

    /// Start from an empty environment: only the variables set after this
    /// reach the child.
    pub fn env_clear(&mut self) -> &mut Self {
        self.base = Base::Cleared;
        self.vars.clear();
        self
    }

    pub fn current_dir(&mut self, directory: impl AsRef<Path>) -> &mut Self {
        self.current_dir = Some(directory.as_ref().to_owned());
        self
    }

    pub fn stdin(&mut self, stream: impl Into<Stream>) -> &mut Self {
        self.stdin = stream.into();
        self
    }

    pub fn stdout(&mut self, stream: impl Into<Stream>) -> &mut Self {
        self.stdout = stream.into();
        self
    }

    pub fn stderr(&mut self, stream: impl Into<Stream>) -> &mut Self {
        self.stderr = stream.into();
        self
    }

    /// The child writes no core dump.
    pub fn without_core_dumps(&mut self) -> &mut Self {
        self.core_dumps = CoreDumps::None;
        self
    }

    /// The child gets `descriptor` at the number it has in this process.
    /// The program keeps it open until it is dropped: drop the program
    /// after the spawn to close this process's copy.
    pub fn hand_over(&mut self, descriptor: OwnedFd) -> &mut Self {
        self.handed_over.push(descriptor);
        self
    }

    pub fn get_program(&self) -> &OsStr {
        &self.program
    }

    pub fn get_args(&self) -> impl Iterator<Item = &OsStr> {
        self.args.iter().map(OsString::as_os_str)
    }

    pub fn get_current_dir(&self) -> Option<&Path> {
        self.current_dir.as_deref()
    }

    /// A `std` command of `program` and `args` with this program's
    /// environment and directory; its streams are the caller's to set.
    pub(crate) fn command<I, S>(&self, program: &OsStr, args: I) -> std::process::Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = std::process::Command::new(program);
        command.args(args);
        if let Base::Cleared = self.base {
            command.env_clear();
        }
        for (key, value) in &self.vars {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        if let Some(directory) = &self.current_dir {
            command.current_dir(directory);
        }
        command
    }
}
