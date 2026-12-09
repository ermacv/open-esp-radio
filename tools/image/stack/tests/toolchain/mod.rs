//! The pinned toolchain as the stack crate's toolchain tests run it: each
//! program writes only its output, into a build directory of this process
//! under `CARGO_TARGET_TMPDIR`, and a later program of the same build may
//! read that output. A source reaches rustc and llc on standard input; a
//! file another program must open by name is a memfd of the test process.
//! Every program starts at the checkout's root, so `rust-toolchain.toml`
//! pins rustc as it pins Cargo's.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses the parts it needs"
)]

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use oer_tools_os_process::Parent;
use oer_tools_repository_toolchain::Tool;

/// The checkout's root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What a build's drop does with its directory when its test fails.
#[derive(Clone, Copy)]
pub enum OnFailure {
    /// The directory goes, as when the test passes.
    Remove,
    /// The directory stays, so that its output can be copied over a
    /// committed fixture; the next process of this number empties it.
    Keep,
}

/// This process's own build directory `<name>-<pid>` below the one Cargo
/// gives this package's integration tests, which its drop removes.
pub struct Build {
    directory: PathBuf,
    on_failure: OnFailure,
}

impl Build {
    /// The build `name`, emptied first: a directory of this name is left by
    /// an ended process whose process number this one has now.
    pub fn new(name: &str, on_failure: OnFailure) -> Self {
        let directory =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        Self {
            directory,
            on_failure,
        }
    }

    /// The directory of the case `name`, made.
    pub fn case(&self, name: &str) -> PathBuf {
        let directory = self.directory.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        let panicking = std::thread::panicking();
        if panicking && matches!(self.on_failure, OnFailure::Keep) {
            return;
        }
        if let Err(error) = std::fs::remove_dir_all(&self.directory)
            && error.kind() != std::io::ErrorKind::NotFound
            && !panicking
        {
            panic!("remove {}: {error}", self.directory.display());
        }
    }
}

/// The pinned program `tool`.
pub fn program(tool: Tool) -> OsString {
    oer_tools_repository_toolchain::program(Parent::test_owner(), tool).unwrap()
}

/// Run `command` at the checkout's root with `input` on its standard input;
/// it must succeed.
pub fn run(command: &mut Command, input: &[u8]) {
    let mut child = command
        .current_dir(root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The pinned rustc's sysroot, as it prints it at the checkout's root.
fn sysroot() -> String {
    let output = Command::new(program(Tool::Rustc))
        .current_dir(root())
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// `--remap-path-prefix=<from>=<to>`.
fn remap(from: &Path, to: &str) -> OsString {
    let mut argument = OsString::from("--remap-path-prefix=");
    argument.push(from);
    argument.push("=");
    argument.push(to);
    argument
}

/// The pinned rustc for RV32 as images run it: frames from
/// `.stack_sizes`, a `no_std` crate of edition 2024 that aborts on panic.
/// The checkout, `directory` and the toolchain's sysroot are remapped (the
/// last match wins, and `directory` lies in the checkout), so no path of
/// this machine is in its output.
pub fn rustc(directory: &Path) -> Command {
    let root = root().canonicalize().unwrap();
    let mut command = Command::new(program(Tool::Rustc));
    command
        .env("RUSTC_BOOTSTRAP", "1")
        .args(["-Z", "emit-stack-sizes"])
        .args(["--edition", "2024"])
        .args(["--target", "riscv32imafc-unknown-none-elf"])
        .args(["-C", "panic=abort"])
        .arg(remap(&root, "/checkout"))
        .arg(remap(directory, "/build"))
        .arg(remap(Path::new(&sysroot()), "/sysroot"));
    command
}

/// The arguments that link a program as images are linked: relocations
/// kept, `_start` the entry, and `keep`, which a program defines to hold
/// what `_start` does not reach, kept through the link's garbage
/// collection; with `link`'s extra linker arguments.
pub fn linked(link: &[&str]) -> Vec<String> {
    ["--emit-relocs", "-e_start", "--undefined=keep"]
        .into_iter()
        .chain(link.iter().copied())
        .flat_map(|argument| ["-C".to_owned(), format!("link-arg={argument}")])
        .collect()
}

/// The checkout's library `name`, whose crate root is `root` below the
/// checkout, compiled for RV32 into `directory` as an image's dependency
/// is: the `--extern` argument of a program that names it.
pub fn library(directory: &Path, name: &str, root: &str) -> OsString {
    run(
        rustc(directory)
            .args(["--crate-type", "rlib", "--crate-name", name])
            .args(["-C", "opt-level=s", "-C", "debuginfo=2"])
            .arg("--out-dir")
            .arg(directory)
            .arg(self::root().join(root)),
        &[],
    );
    let mut argument = OsString::from(format!("{name}="));
    argument.push(directory.join(format!("lib{name}.rlib")));
    argument
}

/// `source`, a `no_std` program with an `_start`, compiled from standard
/// input and linked into `directory` at `optimization` with debug
/// information, and `link`'s extra linker arguments: the ELF's path.
pub fn program_elf(directory: &Path, source: &str, optimization: &str, link: &[&str]) -> PathBuf {
    program_elf_with(directory, source, optimization, link, &[])
}

/// [`program_elf`] with each of `externs`, a [`library`]'s argument, given
/// to the program.
pub fn program_elf_with(
    directory: &Path,
    source: &str,
    optimization: &str,
    link: &[&str],
    externs: &[OsString],
) -> PathBuf {
    let output = directory.join("main.elf");
    let mut command = rustc(directory);
    for argument in externs {
        command.arg("--extern").arg(argument);
    }
    run(
        command
            .args(["--crate-type", "bin", "--crate-name", "main"])
            .args([
                "-C",
                &format!("opt-level={optimization}"),
                "-C",
                "debuginfo=2",
            ])
            .args(linked(link))
            .arg("-o")
            .arg(&output)
            .arg("-"),
        source.as_bytes(),
    );
    output
}
