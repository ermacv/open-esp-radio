//! The `rustfmt` the generator runs to its end, and what that `rustfmt`
//! started, outlive no kill of the generator, through the built
//! `regulatory-generate` itself. This test binary is the runner of the case
//! and, under [`DIRECTORY`], the `rustfmt` the generator finds on its
//! `PATH`: it starts a descendant of its own, publishes both pids and
//! sleeps. No check depends on how long anything took: a wait for a process
//! to publish or to be gone is bounded only so that a fault fails the case
//! instead of hanging it.

use oer_tools_os_process::deadline::Bound;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

/// The directory of a case: set, this binary is the generator's `rustfmt`.
const DIRECTORY: &str = "OER_REGULATORY_GENERATE_ENDING_DIRECTORY";
/// The first argument of the fake `rustfmt`'s own descendant.
const DESCENDANT: &str = "descendant";
/// The file of a case's directory that takes the tool's standard error.
const TOOL_STDERR: &str = "tool.stderr";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the fake `rustfmt` and its descendant sleep at most.
const AWHILE: Duration = Duration::from_secs(120);
/// The case's name.
const CASE: &str = "a_killed_generator_leaves_no_rustfmt_or_descendant";
/// A `db.txt` with the one country the generator selects.
const DB: &str = "country DE: DFS-ETSI\n\t(2400 - 2483.5 @ 40), (100 mW)\n";

type Checked = Result<(), String>;

fn main() -> ExitCode {
    if let Some(directory) = std::env::var_os(DIRECTORY) {
        let verdict = match std::env::args_os().nth(1) {
            Some(first) if first == DESCENDANT => {
                std::thread::sleep(AWHILE);
                Ok(())
            }
            _ => rustfmt(Path::new(&directory)),
        };
        return match verdict {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let filters: Vec<OsString> = std::env::args_os()
        .skip(1)
        .filter(|argument| !argument.to_string_lossy().starts_with('-'))
        .collect();
    let mut report = String::new();
    let mut failed = 0_usize;
    if filters
        .iter()
        .all(|filter| CASE.contains(filter.to_string_lossy().as_ref()))
    {
        let verdict = match tempfile::tempdir() {
            Ok(directory) => killing_the_generator_ends_its_rustfmt(directory.path()),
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
    report.push_str(&format!("ending cases failed: {failed}\n"));
    match (
        failed,
        std::io::stderr().lock().write_all(report.as_bytes()),
    ) {
        (0, Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// The fake `rustfmt`: a descendant of its own, both pids published, then
/// a sleep.
fn rustfmt(directory: &Path) -> Checked {
    let mut descendant = std::process::Command::new(this_binary()?)
        .arg(DESCENDANT)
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

fn this_binary() -> Result<std::path::PathBuf, String> {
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

/// Start the built generator on a valid `db.txt`, with this binary as the
/// `rustfmt` of its `PATH`; kill the generator while `rustfmt` runs and
/// require that `rustfmt` and its descendant are gone.
fn killing_the_generator_ends_its_rustfmt(directory: &Path) -> Checked {
    let bin = directory.join("bin");
    std::fs::create_dir(&bin).map_err(|error| error.to_string())?;
    std::os::unix::fs::symlink(this_binary()?, bin.join("rustfmt"))
        .map_err(|error| error.to_string())?;
    let db = directory.join("db.txt");
    std::fs::write(&db, DB).map_err(|error| error.to_string())?;
    let mut generator = std::process::Command::new(env!("CARGO_BIN_EXE_regulatory-generate"))
        .env_clear()
        .envs(case_environment(directory)?)
        .arg(&db)
        .arg("ending")
        .arg(directory.join("out.rs"))
        .env(DIRECTORY, directory)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(
            std::fs::File::create(directory.join(TOOL_STDERR))
                .map_err(|error| error.to_string())?,
        )
        .spawn()
        .map_err(|error| error.to_string())?;
    let generator_pid = pid(&generator.id().to_string())?;
    let published = directory.join("pids");
    if !within(|| published.exists()) {
        let killed = kill_process(generator_pid, Signal::KILL);
        let waited = generator.wait();
        let said = tool_said(directory);
        return Err(format!(
            "the generator's rustfmt did not publish its pids (the generator's kill: \
             {killed:?}, its wait: {waited:?}); it said: {said}"
        ));
    }
    let pids = std::fs::read_to_string(&published)
        .map_err(|error| error.to_string())?
        .split(' ')
        .map(pid)
        .collect::<Result<Vec<_>, _>>()?;
    kill_process(generator_pid, Signal::KILL).map_err(|error| error.to_string())?;
    if !within(|| generator.try_wait().is_ok_and(|status| status.is_some())) {
        return Err("the generator outlived its kill".to_owned());
    }
    for pid in pids {
        if !within(|| test_kill_process(pid).is_err()) {
            return Err(format!("{pid:?} outlived the killed generator"));
        }
    }
    Ok(())
}
