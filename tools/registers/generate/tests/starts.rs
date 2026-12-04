//! The compiler the signature fixtures are recorded with starts under the
//! stub and ends with its tool. This test binary routes the stub first in
//! its `main`, as every tool does, so it is the runner of the cases, the
//! tool (`--tool`, which records the fixtures under the `Parent` it was
//! routed) and, under [`DIRECTORY`], the `clang` the tool is given: it
//! answers `--version` where the case says so, and otherwise publishes its
//! pid, parent and group with its arguments and sleeps. No check depends on
//! how long anything took: a wait for a process to publish or to be gone is
//! bounded only so that a fault fails the case instead of hanging it.

use oer_tools_os_process::{Parent, deadline::Bound, stub::Role};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

/// The directory of a case: set, this binary is the tool or its `clang`.
const DIRECTORY: &str = "OER_REGISTERS_GENERATE_STARTS_DIRECTORY";
/// A file in a case's directory: the stand-in answers `--version`.
const ANSWERS_VERSION: &str = "answers-version";
/// The file of a case's directory that takes the tool's standard error.
const TOOL_STDERR: &str = "tool.stderr";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the stand-in sleeps at most.
const AWHILE: Duration = Duration::from_secs(120);

type Checked = Result<(), String>;

/// A case: its name, whether `--version` answers, and the argument the
/// hanging start must carry.
type Case = (&'static str, bool, &'static str);

fn main() -> Role<ExitCode> {
    oer_tools_os_process::route(tool)
}

fn tool(parent: Parent) -> ExitCode {
    let Some(directory) = std::env::var_os(DIRECTORY).map(PathBuf::from) else {
        return cases(std::env::args_os().skip(1).collect());
    };
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let verdict = match arguments.first() {
        Some(first) if first == "--tool" => record(parent, &directory),
        _ => clang(&directory, &arguments),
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

/// The tool: record the fixtures with this binary as `clang`.
fn record(parent: Parent, directory: &Path) -> Checked {
    oer_tools_registers_generate::signatures::record_fixtures(
        parent,
        this_binary()?.as_os_str(),
        &directory.join("fixtures"),
    )
    .map_err(|error| error.to_string())
}

/// The stand-in `clang`.
fn clang(directory: &Path, arguments: &[OsString]) -> Checked {
    if arguments.first().is_some_and(|first| first == "--version")
        && directory.join(ANSWERS_VERSION).exists()
    {
        return std::io::stdout()
            .lock()
            .write_all(b"stand-in clang\n")
            .map_err(|error| error.to_string());
    }
    hang(directory, arguments)
}

/// Publish this process's pid, parent, group and `arguments`, then sleep.
fn hang(directory: &Path, arguments: &[OsString]) -> Checked {
    let raw = |pid: Option<Pid>| pid.map_or(0, |pid| pid.as_raw_nonzero().get());
    let facts = format!(
        "{} {} {}\n{}",
        std::process::id(),
        raw(rustix::process::getppid()),
        raw(Some(rustix::process::getpgrp())),
        arguments
            .iter()
            .map(|argument| argument.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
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
    let all: [Case; 2] = [
        (
            "the_compiler_version_starts_under_the_stub_and_ends_with_its_tool",
            false,
            "--version",
        ),
        (
            "the_compiler_tree_starts_under_the_stub_and_ends_with_its_tool",
            true,
            "-ast-dump=json",
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, answers, marker) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        let verdict = match tempfile::tempdir() {
            Ok(directory) => killed_tool_leaves_no_clang(directory.path(), answers, marker),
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

/// Start the tool, wait for the stand-in to publish a start carrying
/// `marker`, require that it leads a group of its own and that its parent
/// is not the tool (the stub is), kill the tool and require that the
/// stand-in is gone.
fn killed_tool_leaves_no_clang(directory: &Path, answers: bool, marker: &str) -> Checked {
    if answers {
        std::fs::write(directory.join(ANSWERS_VERSION), "").map_err(|error| error.to_string())?;
    }
    let mut tool = std::process::Command::new(this_binary()?)
        .env_clear()
        .envs(case_environment(directory)?)
        .arg("--tool")
        .env(DIRECTORY, directory)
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
            "the stand-in did not publish (the tool's kill: {killed:?}, its wait: {waited:?}); it said: {said}"
        ));
    }
    let facts = std::fs::read_to_string(&published).map_err(|error| error.to_string())?;
    let (numbers, arguments) = facts.split_once('\n').ok_or("facts without arguments")?;
    let numbers = numbers.split(' ').map(pid).collect::<Result<Vec<_>, _>>()?;
    let [stand_in, its_parent, its_group] = numbers[..] else {
        return Err(format!("facts {numbers:?}"));
    };
    let checked = if !arguments.contains(marker) {
        Err(format!(
            "the hanging start is `{arguments}`, not one with {marker}"
        ))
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
