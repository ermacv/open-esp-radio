//! The image linker: rustc runs it in place of `rust-lld` for every
//! image (`-C linker`, set by
//! `oer_tools_image_build::compiler::configure`, which builds it from the tree being
//! built).

#![forbid(unsafe_code)]

fn main() -> oer_tools_os_process::stub::Role<std::process::ExitCode> {
    // The heap's limit, first: a program the stub starts runs without it.
    if let Err(code) = oer_tools_image_checks::linker::limit_heap() {
        return oer_tools_os_process::stub::Role::Tool(code);
    }
    oer_tools_os_process::route(link)
}

/// The link, `rust-lld` started under `parent`: one more exec of this
/// binary, as the stub, for every `rust-lld` it starts. The host's files
/// and environment are read here, in this thin line.
fn link(parent: oer_tools_os_process::Parent) -> std::process::ExitCode {
    use oer_tools_image_checks::linker;
    let handed = linker::Handed {
        runtime_link: std::env::var_os(linker::RUNTIME_LINK_ENV).map(Into::into),
        spec: std::env::var_os(linker::strict::SPEC_ENV).map(Into::into),
        harts_isa: std::env::var(linker::HARTS_ISA_ENV).ok(),
        steps: std::env::var_os(linker::STEPS_ENV).map(Into::into),
        stack_sizes: std::env::vars()
            .filter(|(key, _)| oer_tools_chip_facts::stacks::is_size_environment(key))
            .collect(),
    };
    // The host's monotonic clock, from the link's start.
    let origin = std::time::Instant::now();
    let clock = || origin.elapsed();
    let code = linker::run(
        parent,
        &oer_tools_os_durable::Host,
        &clock,
        std::env::args_os().skip(1).collect(),
        &linker::zeroed_inputs(),
        &handed,
    );
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}
