//! The run of a scenario's program to its end, which `cargo hil run` is
//! made of: the program runs in a process group the tool owns, a
//! cancelled tool gives the group its grace before it kills it, and the
//! group dies with the tool however it ends. The binary finds the
//! checkout and the scenario; this library runs what it found, so that a
//! test plays the tool around it.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]

use std::process::ExitCode;

use oer_tools_os_process::{Parent, Program, deadline::Deadline, ending::Ending, grace::Grace};

/// Run `command` in an owned process group to its end; its exit code, in
/// every outcome. A cancelled tool gives the group `grace` before it kills
/// it, and says so when it had to. Its parent is the stub under `parent`.
pub fn owned(
    parent: Parent,
    command: &mut Program,
    grace: Grace,
) -> oer_tools_os_process::Result<ExitCode> {
    let mut child = oer_tools_os_process::owned::Child::spawn_with_grace(parent, command, grace)?;
    let outcome = child.wait_or_end(Deadline::never())?;
    match outcome.ending() {
        Some(Ending::Killed { grace, .. }) => eprintln!(
            "cargo hil: the scenario did not end within its grace of {} s and was killed",
            grace.duration().as_secs()
        ),
        Some(Ending::Unseen {
            grace, unlisted, ..
        }) => eprintln!(
            "cargo hil: the scenario's group could not be listed ({}) and was killed at the \
             end of its grace of {} s",
            unlisted.error(),
            grace.duration().as_secs()
        ),
        Some(Ending::ExitedBefore(_) | Ending::WithinGrace(_)) | None => {}
    }
    Ok(oer_tools_os_process::exit_code(outcome.status()))
}
