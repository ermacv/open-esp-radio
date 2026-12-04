//! The pinned toolchain as the stack crate's toolchain tests run it: each
//! program writes only its output, into a build directory of the test's own
//! under `CARGO_TARGET_TMPDIR`. A source reaches rustc and llc on standard
//! input; a file another program must open by name is a memfd of the test
//! process.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use oer_tools_os_process::Parent;
use oer_tools_repository_toolchain::Tool;

/// The build directory `name` of the test area `area`, empty.
pub fn build_directory(area: &str, name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(area).join(name);
    if let Err(error) = std::fs::remove_dir_all(&directory) {
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

/// The pinned program `tool`.
pub fn program(tool: Tool) -> OsString {
    oer_tools_repository_toolchain::program(Parent::test_owner(), tool).unwrap()
}

/// Run `command` in `directory` with `input` on its standard input; it must
/// succeed.
pub fn run(command: &mut Command, directory: &Path, input: &[u8]) {
    let mut child = command
        .current_dir(directory)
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

/// The pinned rustc's sysroot, as it prints it.
fn sysroot() -> String {
    let output = Command::new(program(Tool::Rustc))
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// The pinned rustc for RV32 as images run it: frames from
/// `.stack_sizes`, a `no_std` crate of edition 2024 that aborts on panic.
/// `directory` and the toolchain's sysroot are remapped, so neither the
/// build directory's path nor the toolchain's place on this machine is in
/// its output.
pub fn rustc(directory: &Path) -> Command {
    let mut command = Command::new(program(Tool::Rustc));
    let mut build = OsString::from("--remap-path-prefix=");
    build.push(directory);
    build.push("=/build");
    command
        .env("RUSTC_BOOTSTRAP", "1")
        .args(["-Z", "emit-stack-sizes"])
        .args(["--edition", "2024"])
        .args(["--target", "riscv32imafc-unknown-none-elf"])
        .args(["-C", "panic=abort"])
        .arg(build)
        .arg(format!("--remap-path-prefix={}=/sysroot", sysroot()));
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

/// `source`, a `no_std` program with an `_start`, compiled from standard
/// input and linked into `directory` at `optimization` with debug
/// information, and `link`'s extra linker arguments: the ELF's path.
pub fn program_elf(directory: &Path, source: &str, optimization: &str, link: &[&str]) -> PathBuf {
    let output = directory.join("main.elf");
    run(
        rustc(directory)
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
        directory,
        source.as_bytes(),
    );
    output
}
