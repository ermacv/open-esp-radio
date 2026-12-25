//! The console taken off USB and put back, under the program and over a restart.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{AskConsole, Console, End, Found, LeaveUsb, Way};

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
        cx.call(
            LeaveUsb {
                micros: 0,
                keep: false,
            },
            ANSWER,
        )?;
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

/// How long a leave the host sees: each length five times, with the take-down's closed clocks
/// and without.
pub fn lengths(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for keep in [true, false] {
        for micros in [10_u32, 20, 50, 100, 200, 500, 1_000, 3_000] {
            let mut seen = Vec::new();
            for _ in 0..5 {
                let from = std::time::Instant::now();
                let say = |what: &str| {
                    println!(
                        "  t={:>6} {micros} {keep} {what}",
                        from.elapsed().as_millis()
                    )
                };
                let answered = cx.call(LeaveUsb { micros, keep }, ANSWER);
                say(&format!("order {answered:?}"));
                answered?;
                let left = cx.leaves_its_boot(Duration::from_secs(2));
                say(&format!("left {left:?}"));
                let by_itself = left.is_ok();
                if !by_itself {
                    cx.leaves_its_boot(Duration::from_secs(10))?;
                }
                say("off");
                let back = cx.console_returned();
                say(&format!("back {back:?}"));
                back?;
                let asked = cx.call(AskConsole, ANSWER);
                say(&format!("asked {asked:?}"));
                asked?;
                std::thread::sleep(Duration::from_millis(300));
                seen.push(by_itself);
            }
            let of = seen.iter().filter(|seen| **seen).count();
            cx.measure(
                "leave",
                serde_json::json!({ "micros": micros, "keep": keep, "seen": of, "of": seen.len() }),
            );
        }
    }
    Ok(())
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
