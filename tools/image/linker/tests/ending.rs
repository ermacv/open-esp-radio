//! The `rust-lld` the image linker starts outlives no kill of the linker,
//! through the built `oer-image-linker` itself. This test binary is the
//! runner of the case and, under [`DIRECTORY`], the `rust-lld` the linker
//! finds on its `PATH`: it publishes its pid and sleeps. No check depends
//! on how long anything took: a wait for a process to publish or to be gone
//! is bounded only so that a fault fails the case instead of hanging it.

use oer_tools_os_process::deadline::Bound;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    ffi::OsString,
    io::Write as _,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

/// The directory of a case: set, this binary is the linker's `rust-lld`.
const DIRECTORY: &str = "OER_IMAGE_LINKER_ENDING_DIRECTORY";
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the fake `rust-lld` sleeps at most.
const AWHILE: Duration = Duration::from_secs(120);
/// The case's name.
const CASE: &str = "a_killed_linker_leaves_no_rust_lld";

type Checked = Result<(), String>;

fn main() -> ExitCode {
    if let Some(directory) = std::env::var_os(DIRECTORY) {
        return match rust_lld(Path::new(&directory)) {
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
            Ok(directory) => killing_the_linker_ends_its_rust_lld(directory.path()),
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

/// The fake `rust-lld`: publish this pid and sleep.
fn rust_lld(directory: &Path) -> Checked {
    let pid = std::process::id().to_string();
    std::fs::write(directory.join("pid.tmp"), pid).map_err(|error| error.to_string())?;
    std::fs::rename(directory.join("pid.tmp"), directory.join("pid"))
        .map_err(|error| error.to_string())?;
    std::thread::sleep(AWHILE);
    Ok(())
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

/// Start the built linker on a link that reaches `rust-lld` at once (no
/// runtime script), with this binary as the `rust-lld` of its `PATH`; kill
/// the linker while `rust-lld` runs and require that `rust-lld` is gone.
fn killing_the_linker_ends_its_rust_lld(directory: &Path) -> Checked {
    let bin = directory.join("bin");
    std::fs::create_dir(&bin).map_err(|error| error.to_string())?;
    let this = std::env::current_exe().map_err(|error| format!("no current exe: {error}"))?;
    std::os::unix::fs::symlink(&this, bin.join("rust-lld")).map_err(|error| error.to_string())?;
    let mut path = OsString::from(&bin);
    if let Some(inherited) = std::env::var_os("PATH") {
        path.push(":");
        path.push(inherited);
    }
    let mut linker = std::process::Command::new(env!("CARGO_BIN_EXE_oer-image-linker"))
        .arg("-o")
        .arg(directory.join("image.elf"))
        .env("PATH", path)
        .env(DIRECTORY, directory)
        .env_remove(oer_tools_image_checks::linker::RUNTIME_LINK_ENV)
        .env_remove(oer_tools_image_checks::linker::strict::SPEC_ENV)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let published = directory.join("pid");
    let linker_pid = pid(&linker.id().to_string())?;
    if !within(|| published.exists()) {
        let killed = kill_process(linker_pid, Signal::KILL);
        let waited = linker.wait();
        return Err(format!(
            "the linker's rust-lld did not publish its pid (the linker's kill: {killed:?}, its \
             wait: {waited:?})"
        ));
    }
    let rust_lld = pid(&std::fs::read_to_string(&published).map_err(|error| error.to_string())?)?;
    kill_process(linker_pid, Signal::KILL).map_err(|error| error.to_string())?;
    if !within(|| linker.try_wait().is_ok_and(|status| status.is_some())) {
        return Err("the linker outlived its kill".to_owned());
    }
    if !within(|| test_kill_process(rust_lld).is_err()) {
        return Err(format!("{rust_lld:?} outlived the killed linker"));
    }
    Ok(())
}
