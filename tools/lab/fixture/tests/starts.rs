//! Both readings of the operator start `id` under the stub, and it ends
//! with its tool. This test binary routes the stub first in its `main`, as
//! every tool does, so it is the runner of the cases, the tool (`--tool
//! <case>`, which reads the operator under the `Parent` it was routed, with
//! this binary for `id`) and, under [`DIRECTORY`], that `id`: it publishes
//! its pid, parent and group and sleeps. No check depends on how long
//! anything took: a wait for a process to publish or to be gone is bounded
//! only so that a fault fails the case instead of hanging it.

use oer_tools_os_process::{Parent, deadline::Bound, stub::Role};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

/// The directory of a case: set, this binary is the tool or its `id`.
const DIRECTORY: &str = "OER_LAB_FIXTURE_STARTS_DIRECTORY";
/// The file of a case's directory that takes the tool's standard error.
const TOOL_STDERR: &str = "tool.stderr";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the stand-in `id` sleeps at most.
const AWHILE: Duration = Duration::from_secs(120);

type Checked = Result<(), String>;

fn main() -> Role<ExitCode> {
    oer_tools_os_process::route(tool)
}

fn tool(parent: Parent) -> ExitCode {
    let Some(directory) = std::env::var_os(DIRECTORY).map(PathBuf::from) else {
        return cases(std::env::args_os().skip(1).collect());
    };
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let verdict = match arguments.split_first() {
        Some((first, rest)) if first == "--tool" => read(parent, rest.first()),
        _ => hang(&directory),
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

/// The tool: read the operator as `case` names, with this binary as `id`.
fn read(parent: Parent, case: Option<&OsString>) -> Checked {
    let id = this_binary()?;
    match case.and_then(|case| case.to_str()) {
        Some("name") => oer_tools_lab_fixture::operator::name(parent, &id).map(|_| ()),
        Some("uid") => oer_tools_lab_fixture::operator::uid(parent, &id, "operator").map(|_| ()),
        _ => return Err("no case".to_owned()),
    }
    .map_err(|error| error.to_string())
}

/// Publish this process's pid, parent and group, then sleep.
fn hang(directory: &Path) -> Checked {
    let raw = |pid: Option<Pid>| pid.map_or(0, |pid| pid.as_raw_nonzero().get());
    let facts = format!(
        "{} {} {}",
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
            "the_operators_name_starts_id_under_the_stub_and_it_ends_with_its_tool",
            "name",
        ),
        (
            "the_operators_uid_starts_id_under_the_stub_and_it_ends_with_its_tool",
            "uid",
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, case) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        let verdict = match tempfile::tempdir() {
            Ok(directory) => killed_tool_leaves_no_id(directory.path(), case),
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

/// Start the tool on `case`, wait for the stand-in `id` to publish,
/// require that it leads a group of its own and that its parent is not the
/// tool (the stub is), kill the tool and require that `id` is gone.
fn killed_tool_leaves_no_id(directory: &Path, case: &str) -> Checked {
    let mut tool = std::process::Command::new(this_binary()?)
        .env_clear()
        .envs(case_environment(directory)?)
        .args(["--tool", case])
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
            "the stand-in id did not publish (the tool's kill: {killed:?}, its wait: {waited:?}); it said: {said}"
        ));
    }
    let numbers = std::fs::read_to_string(&published)
        .map_err(|error| error.to_string())?
        .split(' ')
        .map(pid)
        .collect::<Result<Vec<_>, _>>()?;
    let [id, its_parent, its_group] = numbers[..] else {
        return Err(format!("facts {numbers:?}"));
    };
    let checked = if its_group != id {
        Err(format!(
            "{id:?} runs in group {its_group:?}, not one of its own"
        ))
    } else if its_parent == tool_pid {
        Err(format!("{id:?} has the tool for its parent, not the stub"))
    } else {
        Ok(())
    };
    kill_process(tool_pid, Signal::KILL).map_err(|error| error.to_string())?;
    if !within(|| tool.try_wait().is_ok_and(|status| status.is_some())) {
        return Err("the tool outlived its kill".to_owned());
    }
    if !within(|| test_kill_process(id).is_err()) {
        let killed = kill_process(id, Signal::KILL);
        return Err(format!(
            "{id:?} outlived the killed tool (its own kill: {killed:?})"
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
