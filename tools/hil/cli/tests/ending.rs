//! The tool's process group outlives no ending of the tool, through the
//! built `cargo hil` itself. This test binary is the runner of the cases
//! and, under [`DIRECTORY`], the `cargo` the tool runs (`CARGO`): it answers
//! `metadata` with one scenario and, as `run`, is the scenario, which
//! leaves a descendant; in a case whose directory holds [`HANG`], its
//! `metadata` is the captured child the tool is killed under. No check depends on how long anything took: a wait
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
/// A file in a case's directory: `metadata` publishes its pid and sleeps.
const HANG: &str = "hang";
/// The file of a case's directory that takes the tool's standard error.
const TOOL_STDERR: &str = "tool.stderr";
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
    let all: [(&str, Case); 3] = [
        (
            "a_stopped_tool_stops_its_scenario_and_descendants",
            Case::Scenario(Signal::TERM),
        ),
        (
            "a_killed_tool_leaves_no_scenario_or_descendant",
            Case::Scenario(Signal::KILL),
        ),
        (
            "a_killed_tool_leaves_no_metadata_it_was_reading",
            Case::Metadata,
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, case) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        let verdict = match tempfile::tempdir() {
            Ok(directory) => match case {
                Case::Scenario(signal) => {
                    ending_the_tool_ends_its_scenario(directory.path(), signal)
                }
                Case::Metadata => killing_the_tool_ends_its_metadata(directory.path()),
            },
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

/// What a case ends the tool under.
#[derive(Clone, Copy)]
enum Case {
    /// A scenario `cargo hil run` runs, the tool ended by the signal.
    Scenario(Signal),
    /// The `cargo metadata` whose output the tool reads, the tool killed.
    Metadata,
}

/// This binary as the tool's `cargo` given `first`: `metadata`, `run` (the
/// scenario) or `descendant`.
fn role(directory: &Path, first: Option<OsString>) -> Checked {
    match first.as_ref().and_then(|first| first.to_str()) {
        Some("metadata") if directory.join(HANG).exists() => {
            publish(directory, &std::process::id().to_string())?;
            std::thread::sleep(AWHILE);
            Ok(())
        }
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
    publish(
        directory,
        &format!("{} {}", std::process::id(), descendant.id()),
    )?;
    std::thread::sleep(AWHILE);
    descendant.wait().map_err(|error| error.to_string())?;
    Ok(())
}

/// Publish `pids` as the case directory's `pids`, whole.
fn publish(directory: &Path, pids: &str) -> Checked {
    std::fs::write(directory.join("pids.tmp"), pids).map_err(|error| error.to_string())?;
    std::fs::rename(directory.join("pids.tmp"), directory.join("pids"))
        .map_err(|error| error.to_string())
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

/// Start the built tool as `cargo hil list` on a `cargo metadata` that does
/// not answer, kill the tool and require that the metadata reader is gone.
fn killing_the_tool_ends_its_metadata(directory: &Path) -> Checked {
    std::fs::write(directory.join(HANG), "").map_err(|error| error.to_string())?;
    ending_the_tool_ends_what_it_published(directory, &["list"], Signal::KILL)
}

/// Start the built tool on the fake scenario, wait for the scenario and its
/// descendant, end the tool with `signal` and require that both are gone.
fn ending_the_tool_ends_its_scenario(directory: &Path, signal: Signal) -> Checked {
    ending_the_tool_ends_what_it_published(directory, &["run", "ending"], signal)
}

/// Start the built tool with `arguments`, wait for the processes its fake
/// `cargo` publishes, end the tool with `signal` and require that they are
/// gone.
fn ending_the_tool_ends_what_it_published(
    directory: &Path,
    arguments: &[&str],
    signal: Signal,
) -> Checked {
    let mut tool = std::process::Command::new(env!("CARGO_BIN_EXE_oer-tools-hil-cli"))
        .env_clear()
        .envs(case_environment(directory)?)
        .args(arguments)
        .env("CARGO", this_binary()?)
        .env(DIRECTORY, directory)
        .stdout(std::process::Stdio::null())
        .stderr(
            std::fs::File::create(directory.join(TOOL_STDERR))
                .map_err(|error| error.to_string())?,
        )
        .spawn()
        .map_err(|error| error.to_string())?;
    let published = directory.join("pids");
    if !within(|| published.exists()) {
        let killed = kill_process(pid(&tool.id().to_string())?, Signal::KILL);
        let waited = tool.wait();
        let said = tool_said(directory);
        return Err(format!(
            "the tool's cargo did not publish its pids (the tool's kill: {killed:?}, its wait: \
             {waited:?}); it said: {said}"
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
