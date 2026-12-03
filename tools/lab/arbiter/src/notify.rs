//! Best-effort desktop notifications for the user.

use std::time::Duration;

/// Set to `0` to disable desktop notifications.
const NOTIFY_ENV: &str = "OER_STAND_NOTIFY";

/// Send a desktop notification when `notify-send` is available. Failure never
/// affects arbitration; `notify-send` starts under `parent`.
pub fn send(parent: oer_tools_os_process::Parent, summary: &str, body: &str) {
    if std::env::var(NOTIFY_ENV).is_ok_and(|value| value == "0") || cfg!(test) {
        return;
    }
    let mut command = oer_tools_os_process::Program::new("notify-send");
    command.args(["--app-name=HIL stand", summary, body]);
    let _ = oer_tools_os_process::output(parent, &mut command, Duration::from_secs(5));
}
