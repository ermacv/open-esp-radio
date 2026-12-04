//! The image linker: rustc runs it in place of `rust-lld` for every
//! image (`-C linker`, set by
//! `oer_tools_image_build::compiler::configure`, which builds it from the tree being
//! built).

#![forbid(unsafe_code)]

fn main() -> oer_tools_os_process::stub::Role<std::process::ExitCode> {
    oer_tools_os_process::route(link)
}

/// The link, `rust-lld` started under `parent`: one more exec of this
/// binary, as the stub, for every `rust-lld` it starts.
fn link(parent: oer_tools_os_process::Parent) -> std::process::ExitCode {
    let code = oer_tools_image_checks::linker::run(
        parent,
        std::env::args_os().skip(1).collect(),
        &oer_tools_image_checks::linker::zeroed_inputs(),
    );
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}
