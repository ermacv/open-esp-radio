//! `blobray`: Blobray's general command line over the files a caller
//! names, `ROLE=PATH` ([`oer_analysis_cli::door`]). It knows no
//! project: the repository's own command, `cargo blobray`, which also reads
//! pinned artifacts, is `oer-tools-vendor-blobray`.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]

use oer_analysis_cli::door::{Files, Input, Inputs, PathBinding};
use oer_analysis_riscv_model::Result;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(error) = limit_heap() {
        eprintln!("error: the heap's limit: {error}");
        return ExitCode::FAILURE;
    }
    let args: Vec<_> = std::env::args_os().collect();
    oer_analysis_cli::door::blobray(&args, &mut HostFiles)
}

/// The data limit of this process: 4 GiB.
const HEAP_BYTES: u64 = 4 << 30;

/// Lower this process's soft `RLIMIT_DATA` to [`HEAP_BYTES`], so that a file
/// that asks for more ends this process and not its neighbours. The program
/// starts no other.
///
/// SOURCE: getrlimit(2), `RLIMIT_DATA`: since Linux 4.7 the limit counts the
/// private writable mappings of the process, the heap among them.
fn limit_heap() -> std::io::Result<()> {
    setrlimit(Resource::Data, lowered(getrlimit(Resource::Data)))?;
    Ok(())
}

/// `now` with its soft limit at most [`HEAP_BYTES`], never raised; `None` is
/// no limit.
fn lowered(now: Rlimit) -> Rlimit {
    Rlimit {
        current: [now.current, now.maximum, Some(HEAP_BYTES)]
            .into_iter()
            .flatten()
            .min(),
        maximum: now.maximum,
    }
}

/// The host's files, each at the path its binding names.
struct HostFiles;

impl Files for HostFiles {
    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>> {
        std::fs::read(path).map_err(oer_analysis_riscv_model::storage_io)
    }
}

impl Inputs<PathBinding> for HostFiles {
    /// A path names no set: its input is read by `--isa`, or counted.
    fn resolve(&mut self, PathBinding { role, path }: PathBinding) -> Result<Input> {
        Ok(Input {
            role,
            path,
            isa: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_soft_limit_is_lowered_never_raised_and_the_hard_one_is_kept() {
        for (current, maximum, lowered_to) in [
            (None, None, HEAP_BYTES),
            (Some(8 << 30), Some(16 << 30), HEAP_BYTES),
            (Some(1 << 30), None, 1 << 30),
            (None, Some(2 << 30), 2 << 30),
        ] {
            let limit = lowered(Rlimit { current, maximum });
            assert_eq!((limit.current, limit.maximum), (Some(lowered_to), maximum));
        }
    }
}
