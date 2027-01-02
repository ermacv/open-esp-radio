//! The tool's process group outlives no ending of the tool. This test
//! binary routes the stub first in its `main`, as `cargo hil` does, so it
//! is the runner of the cases and, under `--role`, the tool and its
//! scenario. The tool installs the signal handlers and runs the scenario
//! with [`oer_hil_host_cli::owned`] and the grace `cargo hil run` gives
//! it, as the binary does once it has found its checkout and the scenario;
//! the scenario leaves a descendant. Both mark themselves on a pipe the
//! case made and park until a signal ends them. The tool, the one process
//! a case starts itself, is killed when the case's thread ends, so a
//! runner that is killed leaves none: its stub then ends the scenario.
//!
//! No wait has a deadline: a wait for a mark is a blocking read, a wait for
//! a process's end its pidfd, opened while the process parks. A fault
//! hangs the case instead of failing it. No check depends on how long
//! anything took.

use oer_host_os_process::{Parent, Program, Stream, stub::Role};
use rustix::{
    fd::OwnedFd,
    process::{Pid, PidfdFlags, Signal, kill_process, pidfd_open},
};
use std::{
    ffi::OsString,
    io::{BufRead as _, Write as _},
    path::PathBuf,
    process::ExitCode,
};

type Checked = Result<(), String>;

/// What starts a mark's line.
const MARK: &str = "mark: ";

fn main() -> Role<ExitCode> {
    oer_host_os_process::route(tool)
}

fn tool(parent: Parent) -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    match arguments.next() {
        Some(first) if first == "--role" => role(parent, arguments.next(), arguments.next()),
        first => cases(first.into_iter().chain(arguments).collect()),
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
        report.push_str(&match ending_the_tool_ends_its_scenario(signal) {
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

/// This binary as `name`: `tool`, which `starter` started, `scenario` or
/// `descendant`.
fn role(parent: Parent, name: Option<OsString>, starter: Option<OsString>) -> ExitCode {
    let played = match name.as_ref().and_then(|name| name.to_str()) {
        Some("tool") => match dies_with(starter) {
            Ok(()) => return the_tool(parent),
            Err(why) => Err(why),
        },
        Some("scenario") => scenario(),
        Some("descendant") => mark(&format!("descendant {}", std::process::id()))
            .and_then(|()| -> Checked { parks() }),
        _ => Err("an unknown role".to_owned()),
    };
    match played {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Be killed when the thread of `starter` that started this process ends;
/// a starter that had gone before the ask is a failure.
fn dies_with(starter: Option<OsString>) -> Checked {
    let starter = starter
        .as_ref()
        .and_then(|starter| starter.to_str()?.parse::<i32>().ok())
        .ok_or("no starter")?;
    rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
        .map_err(|error| error.to_string())?;
    match Pid::as_raw(rustix::process::getppid()) == starter {
        true => Ok(()),
        false => Err("the starter had gone".to_owned()),
    }
}

/// The tool: its signal handlers, and the scenario run to its end in a
/// group it owns, with the grace of `cargo hil run`; the scenario's exit
/// code is its own.
fn the_tool(parent: Parent) -> ExitCode {
    let Ok(_signals) = oer_host_os_process::install_signal_handlers() else {
        return ExitCode::FAILURE;
    };
    let Ok(mut scenario) = role_program("scenario") else {
        return ExitCode::FAILURE;
    };
    oer_hil_host_cli::owned(
        parent,
        &mut scenario,
        oer_lab_access::laboratory::ENDS_A_SESSION,
    )
    .map_or(ExitCode::FAILURE, |ran| ran.code)
}

/// The scenario: a descendant of its own, both marked, then it parks.
fn scenario() -> Checked {
    let mut descendant = std::process::Command::new(this_binary()?)
        .args(["--role", "descendant"])
        .spawn()
        .map_err(|error| error.to_string())?;
    mark(&format!("scenario {}", std::process::id()))?;
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    parks()
}

/// Wait for nothing: a parked role ends by a signal.
fn parks() -> ! {
    loop {
        std::thread::park();
    }
}

/// Write `text` as a mark on this process's stdout, in one write.
fn mark(text: &str) -> Checked {
    std::io::stdout()
        .lock()
        .write_all(format!("{MARK}{text}\n").as_bytes())
        .map_err(|error| format!("mark: {error}"))
}

fn this_binary() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("no current exe: {error}"))
}

/// This binary as the role `name`, as a program of the process crate, its
/// stdout the tool's.
fn role_program(name: &str) -> Result<Program, String> {
    let mut program = Program::new(this_binary()?);
    program
        .args(["--role", name])
        .stdin(Stream::null())
        .stdout(Stream::inherit())
        .stderr(Stream::null());
    Ok(program)
}

/// The pidfd of `pid`, which a mark says parks.
fn watch(pid: u32) -> Result<OwnedFd, String> {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| format!("not a pid: {pid}"))?;
    pidfd_open(pid, PidfdFlags::empty()).map_err(|error| format!("pidfd of {pid:?}: {error}"))
}

/// Wait until the process of `pidfd` has exited.
fn ended(pidfd: &OwnedFd) -> Checked {
    loop {
        let mut fds = [rustix::event::PollFd::new(
            pidfd,
            rustix::event::PollFlags::IN,
        )];
        match rustix::event::poll(&mut fds, None) {
            Ok(_) => return Ok(()),
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("poll: {error}")),
        }
    }
}

/// Start the tool on the scenario, read the marks of the scenario and its
/// descendant, end the tool with `signal` and wait until both are gone.
fn ending_the_tool_ends_its_scenario(signal: Signal) -> Checked {
    let (marks, writes) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
        .map_err(|error| format!("pipe: {error}"))?;
    let mut tool = std::process::Command::new(this_binary()?)
        .args(["--role", "tool", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(writes))
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let marked = (|| -> Result<[OwnedFd; 2], String> {
        let mut lines = std::io::BufReader::new(std::fs::File::from(marks)).lines();
        let mut scenario = None;
        let mut descendant = None;
        while scenario.is_none() || descendant.is_none() {
            let line = lines
                .next()
                .ok_or("the marks ended")?
                .map_err(|error| error.to_string())?;
            let Some((name, pid)) = line
                .strip_prefix(MARK)
                .and_then(|mark| mark.split_once(' '))
            else {
                return Err(format!("not a mark: {line}"));
            };
            let pid = pid
                .parse::<u32>()
                .map_err(|_| format!("not a pid: {pid}"))?;
            match name {
                "scenario" => scenario = Some(watch(pid)?),
                "descendant" => descendant = Some(watch(pid)?),
                _ => return Err(format!("not a role: {name}")),
            }
        }
        match (scenario, descendant) {
            (Some(scenario), Some(descendant)) => Ok([scenario, descendant]),
            _ => Err("the scenario did not mark itself".to_owned()),
        }
    })();
    let tool_pid = Pid::from_child(&tool);
    let ending = match &marked {
        // The tool is ended with `signal` once its scenario runs.
        Ok(_) => kill_process(tool_pid, signal),
        // A case that failed leaves nothing running.
        Err(_) => kill_process(tool_pid, Signal::KILL),
    };
    let waited = tool.wait();
    let marked = marked?;
    ending.map_err(|error| format!("{signal:?}: {error}"))?;
    waited.map_err(|error| format!("the tool: {error}"))?;
    for pidfd in &marked {
        ended(pidfd)?;
    }
    Ok(())
}
