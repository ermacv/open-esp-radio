//! A workspace compiler wrapper. Reporting never changes the compiler verdict.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![feature(rustc_private)]
#![forbid(unsafe_code)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "host tool: the ban covers the code an image reaches"
)]

extern crate rustc_public;

mod bridge;
mod report;
mod taken;

use std::{ffi::OsString, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let mut arguments = std::env::args_os();
    let executable = arguments.next().unwrap_or_default();
    let Some(rustc) = arguments.next() else {
        eprintln!("usage: oer-tools-image-compiler-facts <rustc> <rustc arguments...>");
        return ExitCode::FAILURE;
    };
    let arguments: Vec<OsString> = arguments.collect();
    let configuration = report::Configuration::from_arguments(&arguments);
    // Cargo also invokes wrappers for dependencies, host build scripts, macros,
    // compiler probes and type checks: those run the original compiler.
    let Some(configuration) = configuration else {
        // EXEC: the wrapper replaces itself with the compiler, so it starts
        // no child: what ends this process ends the compiler, and its exit
        // is the compiler's own. Only a failed exec returns.
        use std::os::unix::process::CommandExt as _;
        let error = std::process::Command::new(rustc).args(arguments).exec();
        eprintln!("run rustc: {error}");
        return ExitCode::FAILURE;
    };
    let arguments: Result<Vec<_>, _> = std::iter::once(executable)
        .chain(arguments)
        .map(OsString::into_string)
        .collect();
    let Ok(arguments) = arguments else {
        eprintln!("the pinned compiler driver requires UTF-8 arguments");
        return ExitCode::FAILURE;
    };
    let mut collected = None;
    let mut failed = None;
    let status = bridge::run(&arguments, |generated| {
        let report = configuration
            .output
            .is_some()
            .then(|| report::collect(generated.instances, &configuration, generated.source_span));
        collected = report;
        // The taken facts are written when the analysis is done, before
        // code generation, for every crate alike: a crate that links reads
        // them in its own link, by the list written beside its output.
        // A link's list is written after its own crate's sidecar, in the
        // same session, or not at all: an earlier list is removed first.
        let taken = taken::Collection::collect(generated);
        match facts(&Host, taken, generated, &configuration) {
            Ok(()) => std::ops::ControlFlow::Continue(()),
            // The crate is not compiled without its facts: Cargo records it
            // as stale, and the next build compiles it again.
            Err(error) => {
                failed = Some(error.to_string());
                std::ops::ControlFlow::Break(())
            }
        }
    });
    let written = match failed {
        Some(error) => Err(error.into()),
        None if status == ExitCode::SUCCESS => collected
            .as_mut()
            .map_or(Ok(()), |report| report.write(&Host, &configuration)),
        None => Ok(()),
    };
    exit(status, written)
}

/// The file system the driver writes its facts through.
trait Files {
    fn read(&self, path: &std::path::Path) -> std::io::Result<Vec<u8>>;
    fn write(&self, path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()>;
    fn remove(&self, path: &std::path::Path) -> std::io::Result<()>;
}

/// The host's file system.
struct Host;

impl Files for Host {
    fn read(&self, path: &std::path::Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
    fn write(&self, path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::write(path, bytes)
    }
    fn remove(&self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }
}

/// The crate's taken facts and, for a binary, its link's list, written
/// through `files`: a link's list after its own crate's sidecar, in the same
/// session, or not at all, an earlier list removed first.
fn facts(
    files: &impl Files,
    taken: oer_tools_image_taken::Taken,
    generated: &bridge::Generated<'_>,
    configuration: &report::Configuration,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(output) = &configuration.binary {
        taken::remove_link(files, output)?;
    }
    taken::write(files, taken, generated.crate_hash.clone(), configuration)?;
    if let Some(output) = &configuration.binary {
        taken::write_link(files, generated, output, configuration)?;
    }
    Ok(())
}

/// The driver's exit: the compiler's, unless a fact it was to write was
/// not, which fails it.
fn exit(status: ExitCode, written: Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    match written {
        Ok(()) => status,
        Err(error) => {
            eprintln!("error: compiler facts not written: {error}");
            ExitCode::FAILURE
        }
    }
}

fn argument(arguments: &[OsString], name: &str) -> Option<String> {
    arguments.iter().enumerate().find_map(|(index, argument)| {
        let text = argument.to_str()?;
        text.strip_prefix(&format!("{name}="))
            .map(str::to_owned)
            .or_else(|| {
                (text == name)
                    .then(|| arguments.get(index + 1)?.to_str().map(str::to_owned))
                    .flatten()
            })
    })
}

/// The crate's output path without an extension: `<crate><extra-filename>`.
fn output_stem(arguments: &[OsString]) -> Option<PathBuf> {
    let directory = PathBuf::from(argument(arguments, "--out-dir")?);
    let name = argument(arguments, "--crate-name")?;
    let extra = codegen_argument(arguments, "extra-filename").unwrap_or_default();
    Some(directory.join(format!("{name}{extra}")))
}

fn with_suffix(stem: &std::path::Path, suffix: &str) -> PathBuf {
    let mut path = stem.as_os_str().to_owned();
    path.push(suffix);
    PathBuf::from(path)
}

fn codegen_argument(arguments: &[OsString], name: &str) -> Option<String> {
    arguments
        .iter()
        .filter_map(|argument| argument.to_str())
        .find_map(|text| {
            text.strip_prefix(&format!("{name}="))
                .or_else(|| text.strip_prefix(&format!("-C{name}=")))
                .map(str::to_owned)
        })
}

#[cfg(test)]
mod tests {
    use super::{Files, exit, report::Configuration, taken};
    use std::{path::Path, process::ExitCode};

    /// A file system that holds nothing and refuses every write.
    struct Refusing;

    impl Files for Refusing {
        fn read(&self, _: &Path) -> std::io::Result<Vec<u8>> {
            Err(std::io::ErrorKind::NotFound.into())
        }
        fn write(&self, _: &Path, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }
        fn remove(&self, _: &Path) -> std::io::Result<()> {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }

    fn configuration() -> Configuration {
        Configuration {
            limit: 4096,
            output: Some("deps/waker-0123.large-values.json".into()),
            taken: "deps/waker-0123.taken.json".into(),
            manifest: "Cargo.toml".into(),
            metadata_hash: "0123".into(),
            driver_id: "driver".into(),
            binary: None,
        }
    }

    #[test]
    fn a_crate_whose_facts_are_not_written_fails_the_driver() {
        let configuration = configuration();
        let written = taken::write(
            &Refusing,
            oer_tools_image_taken::Taken::default(),
            None,
            &configuration,
        );
        assert!(written.is_err());
        assert_eq!(exit(ExitCode::SUCCESS, written), ExitCode::FAILURE);
        // A list that is not there is removed already.
        assert!(taken::remove_link(&Refusing, Path::new("deps/waker-0123")).is_ok());
        assert_eq!(exit(ExitCode::SUCCESS, Ok(())), ExitCode::SUCCESS);
    }
}
