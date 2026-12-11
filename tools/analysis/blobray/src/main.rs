//! `blobray`: Blobray's general command line over the files a caller
//! names, `ROLE=PATH` ([`oer_tools_analysis_cli::door`]). It knows no
//! project: the repository's own command, `cargo blobray`, which also reads
//! pinned artifacts, is `oer-tools-vendor-blobray`.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]

use oer_tools_analysis_cli::door::{Files, Input, Inputs, PathBinding};
use oer_tools_analysis_riscv_model::Result;
use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(error) =
        oer_tools_os_process::heap::limit(oer_tools_os_process::heap::TOOL_DATA_BYTES)
    {
        eprintln!("error: the heap's limit: {error}");
        return ExitCode::FAILURE;
    }
    let args: Vec<_> = std::env::args_os().collect();
    oer_tools_analysis_cli::door::blobray(&args, &mut HostFiles)
}

/// The host's files, each at the path its binding names.
struct HostFiles;

impl Files for HostFiles {
    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>> {
        std::fs::read(path).map_err(oer_tools_analysis_riscv_model::storage_io)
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
