//! The shell that installs the ESP-IDF tools and builds a project starts
//! under the stub and ends with its tool. This test binary routes the stub
//! first in its `main`, as every tool does, so it is the runner of the
//! case, the tool (`--tool`, which builds a project under the `Parent` it
//! was routed) and, under [`DIRECTORY`], the `git` and `bash` of the tool's
//! `PATH` (links to this binary in the case's directory): `git` answers
//! every request, `rev-parse` with the pinned revision, and `bash`
//! publishes its pid, parent and group and sleeps. No check depends on how
//! long anything took: a wait for a process to publish or to be gone is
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

/// The directory of a case: set, this binary is the tool or a stand-in.
const DIRECTORY: &str = "OER_IMAGE_ESP_IDF_STARTS_DIRECTORY";
/// The ESP-IDF revision the case pins.
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
/// The case's name.
const CASE: &str = "the_esp_idf_shell_starts_under_the_stub_and_ends_with_its_tool";
/// The file of a case's directory that takes the tool's standard error.
const TOOL_STDERR: &str = "tool.stderr";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the stand-in `bash` sleeps at most.
const AWHILE: Duration = Duration::from_secs(120);

type Checked = Result<(), String>;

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
    let verdict = match (name.as_str(), arguments.first()) {
        (_, Some(first)) if first == "--tool" => build(parent, &directory),
        ("git", _) => git(&arguments),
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

/// The tool: build the case's one project against its pins.
fn build(parent: Parent, directory: &Path) -> Checked {
    let project = oer_tools_image_esp_idf::Project {
        name: "project".into(),
        source: directory.join("project"),
        chip: "chip".into(),
        shared: Vec::new(),
    };
    oer_tools_image_esp_idf::build(parent, &directory.join("root"), "chip", &[project])
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// The stand-in `git`: every request succeeds; `rev-parse` answers the
/// pinned revision.
fn git(arguments: &[OsString]) -> Checked {
    if arguments.iter().any(|argument| argument == "rev-parse") {
        return std::io::stdout()
            .lock()
            .write_all(format!("{REVISION}\n").as_bytes())
            .map_err(|error| error.to_string());
    }
    Ok(())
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

/// Run the case unless a filter among `arguments` does not name it; the
/// options a test runner passes are not filters.
fn cases(arguments: Vec<OsString>) -> ExitCode {
    let mut report = String::new();
    let mut failed = 0_usize;
    if arguments
        .iter()
        .filter_map(|argument| argument.to_str())
        .filter(|argument| !argument.starts_with('-'))
        .all(|filter| CASE.contains(filter))
    {
        let verdict = match tempfile::tempdir() {
            Ok(directory) => prepared(directory.path())
                .and_then(|()| killed_tool_leaves_no_shell(directory.path())),
            Err(error) => Err(format!("no directory: {error}")),
        };
        report.push_str(&match &verdict {
            Ok(()) => format!("test {CASE} ... ok\n"),
            Err(why) => {
                failed = failed.saturating_add(1);
                format!("test {CASE} ... FAILED: {why}\n")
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

/// The checkout with its pins, the project and the stand-ins' links in
/// `directory`.
fn prepared(directory: &Path) -> Checked {
    let io = |error: std::io::Error| error.to_string();
    let bin = directory.join("bin");
    std::fs::create_dir_all(&bin).map_err(io)?;
    for program in ["git", "bash"] {
        std::os::unix::fs::symlink(this_binary()?, bin.join(program)).map_err(io)?;
    }
    let pins = directory.join("root/chips/chip/vendor");
    std::fs::create_dir_all(&pins).map_err(io)?;
    std::fs::write(
        pins.join("artifacts.toml"),
        format!(
            "schema = 1\nartifact = []\n\
             [[source]]\nid = \"esp-idf\"\nkind = \"git\"\n\
             repository = \"https://example.invalid/esp-idf\"\nrevision = \"{REVISION}\"\n"
        ),
    )
    .map_err(io)?;
    let project = directory.join("project");
    std::fs::create_dir_all(&project).map_err(io)?;
    std::fs::write(project.join("CMakeLists.txt"), "").map_err(io)?;
    Ok(())
}

/// Start the tool, wait for the stand-in `bash` to publish, require that it
/// leads a group of its own and that its parent is not the tool (the stub
/// is), kill the tool and require that the shell is gone.
fn killed_tool_leaves_no_shell(directory: &Path) -> Checked {
    let mut tool = std::process::Command::new(this_binary()?)
        .env_clear()
        .envs(case_environment(directory)?)
        .arg("--tool")
        .env(DIRECTORY, directory)
        .env(
            oer_tools_os_durable::xdg::ESP_IDF_CACHE_ENV,
            directory.join("cache"),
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
            "the stand-in bash did not publish (the tool's kill: {killed:?}, its wait: \
             {waited:?}); it said: {said}"
        ));
    }
    let numbers = std::fs::read_to_string(&published)
        .map_err(|error| error.to_string())?
        .split(' ')
        .map(pid)
        .collect::<Result<Vec<_>, _>>()?;
    let [shell, its_parent, its_group] = numbers[..] else {
        return Err(format!("facts {numbers:?}"));
    };
    let checked = if its_group != shell {
        Err(format!(
            "{shell:?} runs in group {its_group:?}, not one of its own"
        ))
    } else if its_parent == tool_pid {
        Err(format!(
            "{shell:?} has the tool for its parent, not the stub"
        ))
    } else {
        Ok(())
    };
    kill_process(tool_pid, Signal::KILL).map_err(|error| error.to_string())?;
    if !within(|| tool.try_wait().is_ok_and(|status| status.is_some())) {
        return Err("the tool outlived its kill".to_owned());
    }
    if !within(|| test_kill_process(shell).is_err()) {
        let killed = kill_process(shell, Signal::KILL);
        return Err(format!(
            "{shell:?} outlived the killed tool (its own kill: {killed:?})"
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
