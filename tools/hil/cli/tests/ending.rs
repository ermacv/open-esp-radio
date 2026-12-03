//! The tool's process group outlives no ending of the tool, through the
//! built `cargo hil` itself. This test binary is the runner of the cases
//! and, under [`DIRECTORY`], the `cargo` the tool runs (`CARGO`): it answers
//! `metadata` with one scenario and, as `run`, is the scenario, which
//! leaves a descendant. No check depends on how long anything took: a wait
//! for a process to publish or to be gone is bounded only so that a fault
//! fails the case instead of hanging it.

use oer_tools_os_process::deadline::Bound;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

/// The directory of a case: set, this binary is the tool's `cargo`.
const DIRECTORY: &str = "OER_HIL_CLI_ENDING_DIRECTORY";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the scenario and its descendant sleep at most.
const AWHILE: Duration = Duration::from_secs(120);
/// The one scenario the fake `cargo metadata` lists.
const METADATA: &str = r#"{"packages":[{"name":"oer-hil-scenarios-ending","description":"ends with the tool","metadata":{"open-radio":{"hil-scenario":true}}}]}"#;

type Checked = Result<(), String>;

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    let verdict = match std::env::var_os(DIRECTORY) {
        Some(directory) => role(Path::new(&directory), arguments.next()),
        None => return cases(arguments.collect()),
    };
    match verdict {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Run both cases unless a filter among `arguments` names neither; the
/// options a test runner passes are not filters.
fn cases(arguments: Vec<OsString>) -> ExitCode {
    let filters: Vec<String> = arguments
        .iter()
        .filter_map(|argument| argument.to_str())
        .filter(|argument| !argument.starts_with('-'))
        .map(str::to_owned)
        .collect();
    let all: [(&str, Signal); 2] = [
        (
            "a_stopped_tool_stops_its_scenario_and_descendants",
            Signal::TERM,
        ),
        (
            "a_killed_tool_leaves_no_scenario_or_descendant",
            Signal::KILL,
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, signal) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        let verdict = match tempfile::tempdir() {
            Ok(directory) => ending_the_tool_ends_its_scenario(directory.path(), signal),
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
    report.push_str(&format!("ending cases failed: {failed}\n"));
    match (
        failed,
        std::io::stderr().lock().write_all(report.as_bytes()),
    ) {
        (0, Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// This binary as the tool's `cargo` given `first`: `metadata`, `run` (the
/// scenario) or `descendant`.
fn role(directory: &Path, first: Option<OsString>) -> Checked {
    match first.as_ref().and_then(|first| first.to_str()) {
        Some("metadata") => std::io::stdout()
            .lock()
            .write_all(METADATA.as_bytes())
            .map_err(|error| error.to_string()),
        Some("run") => scenario(directory),
        Some("descendant") => {
            std::thread::sleep(AWHILE);
            Ok(())
        }
        _ => Err("an unknown role".to_owned()),
    }
}

/// The scenario: a descendant of its own, both published, then a sleep.
fn scenario(directory: &Path) -> Checked {
    let mut descendant = std::process::Command::new(this_binary()?)
        .arg("descendant")
        .env(DIRECTORY, directory)
        .spawn()
        .map_err(|error| error.to_string())?;
    let pids = format!("{} {}", std::process::id(), descendant.id());
    std::fs::write(directory.join("pids.tmp"), pids).map_err(|error| error.to_string())?;
    std::fs::rename(directory.join("pids.tmp"), directory.join("pids"))
        .map_err(|error| error.to_string())?;
    std::thread::sleep(AWHILE);
    descendant.wait().map_err(|error| error.to_string())?;
    Ok(())
}

fn this_binary() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("no current exe: {error}"))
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

/// Start the built tool on the fake scenario, wait for the scenario and its
/// descendant, end the tool with `signal` and require that both are gone.
fn ending_the_tool_ends_its_scenario(directory: &Path, signal: Signal) -> Checked {
    let mut tool = std::process::Command::new(env!("CARGO_BIN_EXE_oer-tools-hil-cli"))
        .args(["run", "ending"])
        .env("CARGO", this_binary()?)
        .env(DIRECTORY, directory)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let published = directory.join("pids");
    if !within(|| published.exists()) {
        let killed = kill_process(pid(&tool.id().to_string())?, Signal::KILL);
        let waited = tool.wait();
        return Err(format!(
            "the scenario did not publish its pids (the tool's kill: {killed:?}, its wait: \
             {waited:?})"
        ));
    }
    let pids = std::fs::read_to_string(&published)
        .map_err(|error| error.to_string())?
        .split(' ')
        .map(pid)
        .collect::<Result<Vec<_>, _>>()?;
    kill_process(pid(&tool.id().to_string())?, signal).map_err(|error| error.to_string())?;
    if !within(|| tool.try_wait().is_ok_and(|status| status.is_some())) {
        return Err(format!("the tool outlived {signal:?}"));
    }
    for pid in pids {
        if !within(|| test_kill_process(pid).is_err()) {
            return Err(format!("{pid:?} outlived the tool ended by {signal:?}"));
        }
    }
    Ok(())
}
