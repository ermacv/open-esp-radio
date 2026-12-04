//! The downloads and unpackings of a pinned artifact and of the
//! conformance inputs start under the stub and end with their tool. This
//! test binary routes the stub first in its `main`, as every tool does, so
//! it is the runner of the cases, the tool (`--tool <case>`, which fetches
//! under the `Parent` it was routed) and, under [`DIRECTORY`], the `curl`,
//! `tar` and `git` of the tool's `PATH` (links to this binary in the case's
//! directory): `curl` writes its output where the case says so, and
//! otherwise a stand-in publishes its pid, parent and group with its name
//! and sleeps. No check depends on how long anything took: a wait for a
//! process to publish or to be gone is bounded only so that a fault fails
//! the case instead of hanging it.

use oer_tools_os_process::{Parent, deadline::Bound, stub::Role};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

/// The directory of a case: set, this binary is the tool or a stand-in.
const DIRECTORY: &str = "OER_PINS_ARTIFACTS_STARTS_DIRECTORY";
/// A file in a case's directory: the stand-in `curl` writes these bytes.
const CURL_WRITES: &str = "curl-writes";
/// The bytes of the tarballs the cases pin.
const TARBALL: &[u8] = b"a tarball";
/// The revision the cases pin.
const REVISION: &str = "0123";
/// The file of a case's directory that takes the tool's standard error.
const TOOL_STDERR: &str = "tool.stderr";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long a stand-in sleeps at most.
const AWHILE: Duration = Duration::from_secs(120);

type Checked = Result<(), String>;

/// What a case fetches, and the stand-in that hangs in it.
#[derive(Clone, Copy)]
enum Case {
    /// A file of a pinned git source: `curl`.
    Download,
    /// A member of a pinned release tarball already in the store: `tar`.
    Unpack,
    /// The conformance tests' checkout: `git`.
    Checkout,
    /// The conformance simulator's archive, downloaded: `tar`.
    UnpackSail,
}

impl Case {
    fn name(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::Unpack => "unpack",
            Self::Checkout => "checkout",
            Self::UnpackSail => "unpack-sail",
        }
    }

    fn parse(name: &OsString) -> Option<Self> {
        [
            Self::Download,
            Self::Unpack,
            Self::Checkout,
            Self::UnpackSail,
        ]
        .into_iter()
        .find(|case| name == case.name())
    }

    /// The program that hangs in the case.
    fn hangs(self) -> &'static str {
        match self {
            Self::Download => "curl",
            Self::Unpack | Self::UnpackSail => "tar",
            Self::Checkout => "git",
        }
    }
}

fn main() -> Role<ExitCode> {
    oer_tools_os_process::route(tool)
}

fn tool(parent: Parent) -> ExitCode {
    let Some(directory) = std::env::var_os(DIRECTORY).map(PathBuf::from) else {
        return cases(std::env::args_os().skip(1).collect());
    };
    let mut arguments = std::env::args_os();
    let name = arguments
        .next()
        .and_then(|first| {
            Path::new(&first)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let arguments: Vec<OsString> = arguments.collect();
    let verdict = match arguments.split_first() {
        Some((first, rest)) if first == "--tool" => match rest.first().and_then(Case::parse) {
            Some(case) => fetch(parent, &directory, case),
            None => Err("no case".to_owned()),
        },
        _ => stand_in(&directory, &name, &arguments),
    };
    match verdict {
        Ok(()) => ExitCode::SUCCESS,
        // What failed is the case's diagnosis; a failed write of it is
        // still the failure.
        Err(why) => match std::io::stderr()
            .lock()
            .write_all(format!("{why}\n").as_bytes())
        {
            Ok(()) | Err(_) => ExitCode::FAILURE,
        },
    }
}

/// The tool: fetch what `case` names from the checkout in `directory`.
fn fetch(parent: Parent, directory: &Path, case: Case) -> Checked {
    let root = directory.join("root");
    match case {
        Case::Download | Case::Unpack => {
            oer_tools_pins_artifacts::artifacts::ensure(parent, &root, "chip", case.name())
                .map(|_| ())
        }
        Case::Checkout | Case::UnpackSail => {
            oer_tools_pins_artifacts::artifacts::conformance::fetch(parent, &root).map(|_| ())
        }
    }
    .map_err(|error| error.to_string())
}

/// The stand-in `name`: `curl` writes its output when the case says so;
/// any other start publishes and sleeps.
fn stand_in(directory: &Path, name: &str, arguments: &[OsString]) -> Checked {
    if name == "curl"
        && let Ok(bytes) = std::fs::read(directory.join(CURL_WRITES))
    {
        let output = arguments
            .iter()
            .skip_while(|argument| *argument != "--output")
            .nth(1)
            .ok_or("curl without --output")?;
        return std::fs::write(output, bytes).map_err(|error| error.to_string());
    }
    let raw = |pid: Option<Pid>| pid.map_or(0, |pid| pid.as_raw_nonzero().get());
    let facts = format!(
        "{} {} {}\n{name}",
        std::process::id(),
        raw(rustix::process::getppid()),
        raw(Some(rustix::process::getpgrp())),
    );
    std::fs::write(directory.join("facts.tmp"), facts).map_err(|error| error.to_string())?;
    std::fs::rename(directory.join("facts.tmp"), directory.join("facts"))
        .map_err(|error| error.to_string())?;
    std::thread::sleep(AWHILE);
    Ok(())
}

/// Run every case whose name contains each filter among `arguments`; the
/// options a test runner passes are not filters.
fn cases(arguments: Vec<OsString>) -> ExitCode {
    let filters: Vec<String> = arguments
        .iter()
        .filter_map(|argument| argument.to_str())
        .filter(|argument| !argument.starts_with('-'))
        .map(str::to_owned)
        .collect();
    let all = [
        (
            "a_download_starts_under_the_stub_and_ends_with_its_tool",
            Case::Download,
        ),
        (
            "an_unpacking_starts_under_the_stub_and_ends_with_its_tool",
            Case::Unpack,
        ),
        (
            "the_conformance_checkout_starts_under_the_stub_and_ends_with_its_tool",
            Case::Checkout,
        ),
        (
            "the_simulator_unpacking_starts_under_the_stub_and_ends_with_its_tool",
            Case::UnpackSail,
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, case) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        let verdict = match tempfile::tempdir() {
            Ok(directory) => prepared(directory.path(), case)
                .and_then(|()| killed_tool_leaves_no_stand_in(directory.path(), case)),
            Err(error) => Err(format!("no directory: {error}")),
        };
        report.push_str(&match &verdict {
            Ok(()) => format!("test {name} ... ok\n"),
            Err(why) => {
                failed = failed.saturating_add(1);
                format!("test {name} ... FAILED: {why}\n")
            }
        });
    }
    report.push_str(&format!("start cases failed: {failed}\n"));
    match (
        failed,
        std::io::stderr().lock().write_all(report.as_bytes()),
    ) {
        (0, Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// The checkout, the store and the stand-ins' links of `case` in
/// `directory`.
fn prepared(directory: &Path, case: Case) -> Checked {
    let io = |error: std::io::Error| error.to_string();
    let root = directory.join("root");
    let bin = directory.join("bin");
    std::fs::create_dir_all(&bin).map_err(io)?;
    for program in ["curl", "tar", "git"] {
        std::os::unix::fs::symlink(this_binary()?, bin.join(program)).map_err(io)?;
    }
    let tarball = oer_tools_os_durable::sha256_bytes(TARBALL);
    let manifest = format!(
        "schema = 1\n\
         [[source]]\nid = \"vendor\"\nkind = \"git\"\n\
         repository = \"https://github.com/o/r\"\nrevision = \"{REVISION}\"\n\
         [[source]]\nid = \"release\"\nkind = \"release\"\n\
         repository = \"https://github.com/o/r\"\nrevision = \"{REVISION}\"\n\
         asset = \"a.tar.gz\"\nsha256 = \"{tarball}\"\n\
         [[artifact]]\nid = \"download\"\nsource = \"vendor\"\npath = \"lib.a\"\nsha256 = \"00\"\n\
         [[artifact]]\nid = \"unpack\"\nsource = \"release\"\npath = \"lib.a\"\nsha256 = \"00\"\n"
    );
    let pins = root.join("chips/chip/vendor");
    std::fs::create_dir_all(&pins).map_err(io)?;
    std::fs::write(pins.join("artifacts.toml"), manifest).map_err(io)?;
    // The release tarball lies in the store as pinned: only `tar` runs.
    let release = root
        .join(oer_tools_pins_artifacts::CACHE)
        .join("release")
        .join(REVISION);
    std::fs::create_dir_all(&release).map_err(io)?;
    std::fs::write(release.join("a.tar.gz"), TARBALL).map_err(io)?;
    let inputs = root.join(oer_tools_pins_artifacts::artifacts::conformance::INPUTS);
    std::fs::create_dir_all(inputs.parent().ok_or("no inputs directory")?).map_err(io)?;
    std::fs::write(
        &inputs,
        format!(
            "schema = 1\n\
             [arch-test]\nrepository = \"https://example.invalid/arch-test\"\n\
             tag = \"t\"\nrevision = \"{REVISION}\"\n\
             [[arch-test.suite]]\nname = \"I\"\nmarch = \"rv32i\"\n\
             [sail]\nurl = \"https://example.invalid/sail.tar.gz\"\n\
             sha256 = \"{tarball}\"\nbinary = \"sail\"\n"
        ),
    )
    .map_err(io)?;
    if let Case::UnpackSail = case {
        // The checkout is in the store; the archive is downloaded first.
        std::fs::create_dir_all(
            directory
                .join("store/riscv-arch-test")
                .join(REVISION)
                .join(".git"),
        )
        .map_err(io)?;
        std::fs::write(directory.join(CURL_WRITES), TARBALL).map_err(io)?;
    }
    Ok(())
}

/// Start the tool on `case`, wait for the stand-in that hangs in it to
/// publish, require that it leads a group of its own and that its parent is
/// not the tool (the stub is), kill the tool and require that the stand-in
/// is gone.
fn killed_tool_leaves_no_stand_in(directory: &Path, case: Case) -> Checked {
    let mut tool = std::process::Command::new(this_binary()?)
        .env_clear()
        .envs(case_environment(directory)?)
        .args(["--tool", case.name()])
        .env(DIRECTORY, directory)
        .env(
            oer_tools_pins_artifacts::artifacts::STORE_ENV,
            directory.join("store"),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(
            std::fs::File::create(directory.join(TOOL_STDERR))
                .map_err(|error| error.to_string())?,
        )
        .spawn()
        .map_err(|error| error.to_string())?;
    let tool_pid = pid(&tool.id().to_string())?;
    let published = directory.join("facts");
    if !within(|| published.exists()) {
        let killed = kill_process(tool_pid, Signal::KILL);
        let waited = tool.wait();
        let said = tool_said(directory);
        return Err(format!(
            "no stand-in published (the tool's kill: {killed:?}, its wait: {waited:?}); it said: {said}"
        ));
    }
    let facts = std::fs::read_to_string(&published).map_err(|error| error.to_string())?;
    let (numbers, name) = facts.split_once('\n').ok_or("facts without a name")?;
    let numbers = numbers.split(' ').map(pid).collect::<Result<Vec<_>, _>>()?;
    let [stand_in, its_parent, its_group] = numbers[..] else {
        return Err(format!("facts {numbers:?}"));
    };
    let checked = if name != case.hangs() {
        Err(format!("`{name}` hangs, not `{}`", case.hangs()))
    } else if its_group != stand_in {
        Err(format!(
            "{stand_in:?} runs in group {its_group:?}, not one of its own"
        ))
    } else if its_parent == tool_pid {
        Err(format!(
            "{stand_in:?} has the tool for its parent, not the stub"
        ))
    } else {
        Ok(())
    };
    kill_process(tool_pid, Signal::KILL).map_err(|error| error.to_string())?;
    if !within(|| tool.try_wait().is_ok_and(|status| status.is_some())) {
        return Err("the tool outlived its kill".to_owned());
    }
    if !within(|| test_kill_process(stand_in).is_err()) {
        let killed = kill_process(stand_in, Signal::KILL);
        return Err(format!(
            "{stand_in:?} outlived the killed tool (its own kill: {killed:?})"
        ));
    }
    checked
}

fn this_binary() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("no current exe: {error}"))
}

/// The whole environment of the tool a case starts, nothing inherited:
/// `PATH` is the case's `bin/` of stand-ins alone, so a program the case
/// does not stand in is not found, and every directory a tool may use lies
/// below the case's directory.
fn case_environment(directory: &Path) -> Result<Vec<(&'static str, PathBuf)>, String> {
    let bin = directory.join("bin");
    std::fs::create_dir_all(&bin).map_err(|error| error.to_string())?;
    let mut environment = vec![("PATH", bin)];
    for (name, relative) in [
        ("HOME", "home"),
        ("TMPDIR", "tmp"),
        ("XDG_CACHE_HOME", "xdg/cache"),
        ("XDG_CONFIG_HOME", "xdg/config"),
        ("XDG_DATA_HOME", "xdg/data"),
        ("XDG_STATE_HOME", "xdg/state"),
        ("XDG_RUNTIME_DIR", "xdg/runtime"),
    ] {
        let path = directory.join(relative);
        std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
        environment.push((name, path));
    }
    Ok(environment)
}

/// What the tool a case started wrote to its standard error.
fn tool_said(directory: &Path) -> String {
    std::fs::read_to_string(directory.join(TOOL_STDERR)).unwrap_or_default()
}

/// `condition` within [`PATIENCE`].
fn within(mut condition: impl FnMut() -> bool) -> bool {
    let bound = Bound::after(Instant::now(), PATIENCE);
    while !bound.has_passed(Instant::now()) {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    condition()
}

fn pid(text: &str) -> Result<Pid, String> {
    text.parse::<i32>()
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| format!("not a pid: {text}"))
}
