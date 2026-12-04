//! The host tools that repository builds run, located one way.
//!
//! Every tool has an override variable ([`Tool::variable`]); a non-empty
//! value names the program. Otherwise Cargo and `rustc` are looked up on
//! `PATH`, and the LLVM tools are the `llvm-tools` component of
//! the Rust toolchain `rust-toolchain.toml` pins at the root of the checkout
//! the tool was built from (`rustc` is asked there): its sysroot's
//! `lib/rustlib/<host>/bin`, never an unrelated LLVM on `PATH`, whose bitcode
//! and relocation support need not match the compiler's.
//!
//! [`versions`] records the tools a build ran.

#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use oer_tools_os_process::{Parent, Program};

pub mod workspace;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A host tool that repository builds run.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Tool {
    Cargo,
    Rustc,
    LlvmNm,
    LlvmObjcopy,
    LlvmObjdump,
}

impl Tool {
    /// Every tool, in the order evidence records them.
    pub const ALL: [Self; 5] = [
        Self::Rustc,
        Self::Cargo,
        Self::LlvmObjcopy,
        Self::LlvmNm,
        Self::LlvmObjdump,
    ];

    /// The tool's program name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Rustc => "rustc",
            Self::LlvmNm => "llvm-nm",
            Self::LlvmObjcopy => "llvm-objcopy",
            Self::LlvmObjdump => "llvm-objdump",
        }
    }

    /// The variable that overrides the tool's program.
    pub fn variable(self) -> &'static str {
        match self {
            Self::Cargo => "CARGO",
            Self::Rustc => "RUSTC",
            Self::LlvmNm => "LLVM_NM",
            Self::LlvmObjcopy => "LLVM_OBJCOPY",
            Self::LlvmObjdump => "LLVM_OBJDUMP",
        }
    }

    fn in_sysroot(self) -> bool {
        matches!(self, Self::LlvmNm | Self::LlvmObjcopy | Self::LlvmObjdump)
    }

    /// The arguments with which the tool prints its version.
    fn version_arguments(self) -> &'static [&'static str] {
        match self {
            Self::Rustc => &["-vV"],
            Self::Cargo => &["-Vv"],
            _ => &["--version"],
        }
    }
}

/// The program that runs `tool` in this process's environment; locating an
/// LLVM tool runs `rustc` as a child of `parent`.
pub fn program(parent: Parent, tool: Tool) -> Result<OsString> {
    program_in(
        tool,
        |name| std::env::var_os(name),
        |rustc| sysroot_bin(parent, rustc),
        Path::is_file,
    )
}

/// Cargo, as [`program`] locates it: a non-empty `CARGO` (set when Cargo
/// runs the tool), else `cargo`.
pub fn cargo_program(parent: Parent) -> OsString {
    program(parent, Tool::Cargo).unwrap_or_else(|_| Tool::Cargo.name().into())
}

/// Cargo started in `directory`.
pub fn cargo_in(parent: Parent, directory: &Path) -> Program {
    let mut command = Program::new(cargo_program(parent));
    command.current_dir(directory);
    command
}

/// `tool` as a command, without arguments.
pub fn command(parent: Parent, tool: Tool) -> Result<Program> {
    Ok(Program::new(program(parent, tool)?))
}

/// [`program`] with `variable` reading the environment, `bin` giving the
/// directory of the toolchain's LLVM tools and `is_file` saying whether a
/// tool is there.
pub fn program_in(
    tool: Tool,
    variable: impl Fn(&str) -> Option<OsString>,
    bin: impl FnOnce(&OsStr) -> Result<PathBuf>,
    is_file: impl Fn(&Path) -> bool,
) -> Result<OsString> {
    if let Some(program) = variable(tool.variable()).filter(|value| !value.is_empty()) {
        return Ok(program);
    }
    if !tool.in_sysroot() {
        return Ok(tool.name().into());
    }
    let rustc = variable(Tool::Rustc.variable())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| Tool::Rustc.name().into());
    let path = bin(&rustc)?.join(format!("{}{}", tool.name(), std::env::consts::EXE_SUFFIX));
    if is_file(&path) {
        Ok(path.into_os_string())
    } else {
        Err(format!(
            "the active Rust toolchain lacks {}; install its llvm-tools component, or set {}",
            path.display(),
            tool.variable()
        )
        .into())
    }
}

/// The LLD the active Rust toolchain ships,
/// `<sysroot>/lib/rustlib/<host>/bin/gcc-ld/ld.lld`, for the host tools that
/// link RV32 images themselves: an unrelated LLD on `PATH`, such as
/// Ubuntu's LLD 18, need not link them.
pub fn lld(parent: Parent) -> Result<PathBuf> {
    let rustc = program(parent, Tool::Rustc)?;
    let path = sysroot_bin(parent, &rustc)?
        .join("gcc-ld")
        .join(format!("ld.lld{}", std::env::consts::EXE_SUFFIX));
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("the active Rust toolchain ships no {}", path.display()).into())
    }
}

/// `<sysroot>/lib/rustlib/<host>/bin` of `rustc` started at the root of
/// the checkout this tool was built from ([`printed`]).
fn sysroot_bin(parent: Parent, rustc: &OsStr) -> Result<PathBuf> {
    sysroot_bin_at(
        &oer_tools_repository_checkout::built_root(),
        printed(parent, rustc),
    )
}

/// What `program` prints for `arguments` when it is started in `directory`,
/// which its callers make the root of the checkout this tool was built
/// from: rustup's `rustc` and `cargo` then select the toolchain that
/// checkout's `rust-toolchain.toml` pins, wherever the tool runs.
fn printed(parent: Parent, program: &OsStr) -> impl Fn(&Path, &[&str]) -> Result<String> {
    move |directory, arguments| {
        let output = oer_tools_os_process::capture(
            parent,
            Program::new(program).current_dir(directory).args(arguments),
        )?;
        Ok(String::from_utf8(output.stdout)?)
    }
}

/// `<sysroot>/lib/rustlib/<host>/bin` from what `text` answers for rustc's
/// `arguments` started in `root`.
fn sysroot_bin_at(root: &Path, text: impl Fn(&Path, &[&str]) -> Result<String>) -> Result<PathBuf> {
    let sysroot = text(root, &["--print", "sysroot"])?;
    Ok(Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(host_of(&text(root, &["-vV"])?)?)
        .join("bin"))
}

/// The host target triple `rustc -vV` printed in `verbose`.
fn host_of(verbose: &str) -> Result<String> {
    Ok(verbose
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("rustc -vV names no host")?
        .to_owned())
}

/// The host target triple of the Rust toolchain the checkout this tool was
/// built from pins (`rustc` is asked at its root, [`printed`]), for a build
/// of a workspace whose Cargo configuration defaults to a chip target.
pub fn host_target(parent: Parent) -> Result<String> {
    let rustc = program(parent, Tool::Rustc)?;
    host_target_at(
        &oer_tools_repository_checkout::built_root(),
        printed(parent, &rustc),
    )
}

/// The host target triple from what `text` answers for rustc's `-vV`
/// started in `root`.
fn host_target_at(root: &Path, text: impl Fn(&Path, &[&str]) -> Result<String>) -> Result<String> {
    host_of(&text(root, &["-vV"])?)
}

/// Fails unless `tool` is present and runs.
pub fn require(parent: Parent, tool: Tool) -> Result<()> {
    require_program(parent, &program(parent, tool)?)
}

/// Fails unless `program` runs with `--version`: a host program a workload
/// or fixture needs besides the toolchain.
pub fn require_program(parent: Parent, program: &OsStr) -> Result<()> {
    let mut command = Program::new(program);
    command.arg("--version");
    match oer_tools_os_process::output(parent, &mut command, std::time::Duration::from_secs(60)) {
        Ok(output) if output.status.success() => Ok(()),
        _ => Err(format!(
            "required program `{}` is unavailable",
            Path::new(program).display()
        )
        .into()),
    }
}

/// A tool as a build ran it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolVersion {
    pub tool: Tool,
    /// The program that ran, or the tool's name when it cannot be located.
    pub program: String,
    /// What the program printed for its version; `None` when it did not run.
    pub version: Option<String>,
}

/// Every tool of [`Tool::ALL`] with the version it reports now, started at
/// the root of the checkout this tool was built from, as the build runs it
/// ([`printed`]). Call it when a build runs, so the record names the tools
/// that produced the image.
pub fn versions(parent: Parent) -> Vec<ToolVersion> {
    versions_at(
        &oer_tools_repository_checkout::built_root(),
        |tool| program(parent, tool),
        |program, directory, arguments| {
            let mut command = Program::new(program);
            command.current_dir(directory).args(arguments);
            let output = oer_tools_os_process::output(
                parent,
                &mut command,
                std::time::Duration::from_secs(60),
            )
            .ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        },
    )
}

/// Every tool of [`Tool::ALL`] as `locate` finds it, with what `version`
/// answers for its version arguments started in `root`.
fn versions_at(
    root: &Path,
    locate: impl Fn(Tool) -> Result<OsString>,
    version: impl Fn(&OsStr, &Path, &[&str]) -> Option<String>,
) -> Vec<ToolVersion> {
    Tool::ALL
        .into_iter()
        .map(|tool| match locate(tool) {
            Ok(program) => ToolVersion {
                tool,
                version: version(&program, root, tool.version_arguments()),
                program: program.to_string_lossy().into_owned(),
            },
            Err(_) => ToolVersion {
                tool,
                program: tool.name().to_owned(),
                version: None,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests;
