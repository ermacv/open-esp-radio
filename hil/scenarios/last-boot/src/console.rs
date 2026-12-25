//! The console taken off USB and put back, under the program and over a restart.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{
    AskConsole, Console, End, Found, LeaveUsb, REFUSED, SayWell, Way,
};

/// The bound of an answer.
const ANSWER: Duration = Duration::from_secs(5);
/// The bound of the leave, which comes 200 ms behind its answer.
const LEAVES: Duration = Duration::from_secs(5);
/// How often the program takes its console off USB.
const LEAVES_USB: u32 = 3;

/// A restart leaves the console alone, so the program behind it finds it as wanted. Then the
/// program takes it down and has it again, three times: each time it is set up, the host sees
/// it go, and the same boot answers. Last the program restarts with its console down, which the
/// next start's bootstrap has to set up before the program finds it as wanted.
///
/// SOURCE: HW_S31_USB_BLOCK_RESET_20261225.
pub fn comes_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(End(Way::Restart), ANSWER)?;
    cx.leaves_its_boot(LEAVES)?;
    cx.follow_restart()?;
    is(cx, 1, Found::AsWanted)?;
    for on in 2..=LEAVES_USB + 1 {
        cx.call(LeaveUsb, ANSWER)?;
        let left = cx.leaves_its_boot(LEAVES)?;
        cx.console_returned()?;
        cx.measure(
            "console-left",
            serde_json::json!({ "on": on, "after_ms": left.as_millis() }),
        );
        is(cx, on, Found::SetUp)?;
    }
    cx.call(End(Way::RestartWithoutConsole), ANSWER)?;
    cx.leaves_its_boot(LEAVES)?;
    cx.follow_restart()?;
    is(cx, 1, Found::AsWanted)
}

/// Two starts refuse one after the other, each before its executor runs, so before anything
/// switched the console on. The second of them says of the first on the early writer, and is
/// heard on the console that the host has open: its own end resets the whole chip, so what is
/// heard there is no later start's.
pub fn is_heard_before_it_is_on(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(SayWell, ANSWER)?;
    cx.call(End(Way::RefusedStarts(2)), ANSWER)?;
    cx.leaves_its_boot(LEAVES)?;
    let told = format!("previous boot failure: {REFUSED}");
    let heard = cx.heard()?.iter().any(|line| line.contains(&told));
    cx.follow_restart()?;
    is(cx, 1, Found::AsWanted)?;
    heard
        .then_some(())
        .ok_or_else(|| Failure::Fail(format!("the refused start did not say: {told}")))
}

/// The program switched its console on so often, and found it so the last time.
fn is(cx: &mut Cx<'_>, on: u32, found: Found) -> Result<(), Failure> {
    let told = cx.call(AskConsole, ANSWER)?;
    let wanted = Console { on, found };
    if told == wanted {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "the console is {told:?}, not {wanted:?}"
        )))
    }
}
