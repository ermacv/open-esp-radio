//! The fixture's operator as `id` names it: the user an unprivileged
//! install runs as, and the identifier the privileged apply holds it to.

use oer_tools_os_process::Parent;
use std::path::Path;

/// The `id` of the host's base system, which both readings start.
pub const ID: &str = "/usr/bin/id";

/// How long `id` may take.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(5);

/// The name of the user this process runs as: `id -un`, with `id` the
/// program at `id`, started under `parent`.
pub fn name(parent: Parent, id: &Path) -> crate::Result<String> {
    let mut command = oer_tools_os_process::Program::new(id);
    command.arg("-un");
    let output = oer_tools_os_process::output(parent, &mut command, ANSWER)?;
    if !output.status.success() {
        return Err("cannot resolve the non-root fixture operator".into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

/// The user identifier of `operator`: `id -u operator`, with `id` the
/// program at `id`, started under `parent`; none when `id` names no such
/// user.
pub fn uid(parent: Parent, id: &Path, operator: &str) -> crate::Result<Option<String>> {
    let mut command = oer_tools_os_process::Program::new(id);
    command.args(["-u", operator]);
    let output = oer_tools_os_process::output(parent, &mut command, ANSWER)?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8(output.stdout)?.trim().to_owned()))
}
