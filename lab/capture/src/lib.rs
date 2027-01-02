//! A capture of the air on a radio of the laboratory's, whichever machine has it (README.md): the
//! router over SSH, or this host.
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

pub mod channel;
pub mod monitor;
pub mod stderr;

pub type Result<T> = std::result::Result<T, String>;

/// A machine whose shell runs scripts. What a script holds is in no argument list.
pub trait Machine {
    /// `script`'s standard output when it exits with 0.
    ///
    /// # Errors
    /// Why not.
    fn run(&mut self, script: &str) -> Result<String>;

    /// Start `script` with piped output, which the caller owns until it is stopped.
    ///
    /// # Errors
    /// It did not start.
    fn start(&self, script: &str) -> Result<oer_host_os_process::owned::Child>;

    /// Another way to the same machine, for a script beside this one.
    #[must_use]
    fn another(&self) -> Self;
}

/// `text` as one word of a shell.
pub fn quote(text: &str) -> Result<String> {
    shlex::try_quote(text)
        .map(|word| word.into_owned())
        .map_err(|error| error.to_string())
}
