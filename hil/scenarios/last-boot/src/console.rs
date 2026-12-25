//! The console's block reset under the running program: what it leaves, and how the host comes
//! back. A try, on a branch: it measures, and fails only where a way back is not there.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_last_boot::{AskTimes, AskWords, End, MOMENTS, Times, TryReset, Variant, Way};
use oer_protocols_hil_protocol::base::GetBootStatus;

use crate::{ANSWER, WATCHDOG_OF_ALL};

/// The program makes its own way back 10 s after a try; the bound is a little above it.
const OWN_WAY: Duration = Duration::from_secs(12);
/// The console's return, from its leave to the boot's answer.
const RETURN: Duration = Duration::from_secs(8);

const LEAVE: Variant = Variant::LeaveAndPulse { micros: 10_000 };
const SHORT_LEAVE: Variant = Variant::LeaveAndPulse { micros: 10 };

/// A start whose next failure is the second of its row, and so ends in the widest reset.
fn prepared(cx: &mut Cx<'_>) -> Result<(), Failure> {
    crate::end(cx, Way::Restart)?;
    crate::end(cx, Way::Fault)?;
    Ok(())
}

fn words(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    for (moment, at) in (0_u8..).zip(MOMENTS) {
        let words = cx.call(AskWords(moment), ANSWER)?;
        if words.taken {
            let block: Vec<_> = words.block.iter().map(|word| format!("{word:x}")).collect();
            cx.measure(
                format!("{name}/{at}"),
                serde_json::json!({
                    "block-from-0x4": block.join(" "),
                    "clocks": words.clocks.map(|word| format!("{word:x}")),
                }),
            );
        }
    }
    Ok(())
}

fn told(
    cx: &mut Cx<'_>,
    name: &str,
    host: &serde_json::Value,
    times: Times,
) -> Result<(), Failure> {
    cx.measure(
        name,
        serde_json::json!({ "host": host, "device_micros": format!("{times:?}") }),
    );
    words(cx, name)
}

/// The words as a start behind a power-on receives them.
pub fn power_on_words(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.power_cycle()?;
    words(cx, "power-on")
}

/// Both ways back, before anything needs them: nothing is written, and the program finds
/// nobody asking.
pub fn ways_back(cx: &mut Cx<'_>) -> Result<(), Failure> {
    prepared(cx)?;
    leaves(cx, "own-way-back", Variant::Nothing)?;
    // Now nobody comes to the console that is back: the program asks for the widest reset.
    cx.call(TryReset(Variant::Nothing), ANSWER)?;
    let left = cx.leaves_its_boot(OWN_WAY)?;
    cx.follow_restart_unread(Duration::from_secs(13))?;
    let status = cx.call(GetBootStatus, ANSWER)?;
    cx.measure(
        "widest-reset",
        serde_json::json!({
            "left_ms": left.as_millis(),
            "cause": status.raw_reset_reason,
            "end": format!("{:?}", status.end),
        }),
    );
    if status.raw_reset_reason != WATCHDOG_OF_ALL {
        return Err(Failure::Fail(format!(
            "the program's last way back gave the cause {:#x}",
            status.raw_reset_reason
        )));
    }
    Ok(())
}

pub fn tries(cx: &mut Cx<'_>) -> Result<(), Failure> {
    prepared(cx)?;
    words(cx, "restart")?;
    for round in 1..=3 {
        pulse(cx, &format!("A{round}"))?;
        leaves(cx, &format!("B{round}"), LEAVE)?;
        leaves(cx, &format!("C{round}"), SHORT_LEAVE)?;
    }
    Ok(())
}

/// The pulse and the leave, once each: for a second board.
pub fn once(cx: &mut Cx<'_>) -> Result<(), Failure> {
    prepared(cx)?;
    words(cx, "restart")?;
    pulse(cx, "A")?;
    leaves(cx, "B", LEAVE)
}

/// The pulse alone. The host opens nothing until the console left: it asks once on the console
/// it has.
fn pulse(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    let began = Instant::now();
    cx.call(TryReset(Variant::Pulse), ANSWER)?;
    std::thread::sleep(Duration::from_secs(1));
    let asked = match cx.call(AskTimes, Duration::from_secs(4)) {
        Ok(times) => {
            let host = serde_json::json!("answered on the console it had");
            return told(cx, name, &host, times);
        }
        Err(error) => format!("{error:?}"),
    };
    let left = cx.leaves_its_boot(OWN_WAY);
    let left_after = began.elapsed();
    let back = cx.console_returned(RETURN)?;
    let times = cx.call(AskTimes, ANSWER)?;
    let host = serde_json::json!({
        "asked": asked,
        "left": format!("{left:?}"),
        "left_after_order_ms": left_after.as_millis(),
        "back_ms": back.as_millis(),
    });
    told(cx, name, &host, times)
}

fn leaves(cx: &mut Cx<'_>, name: &str, variant: Variant) -> Result<(), Failure> {
    cx.call(TryReset(variant), ANSWER)?;
    let left = cx.leaves_its_boot(OWN_WAY)?;
    let back = cx.console_returned(RETURN)?;
    let times = cx.call(AskTimes, ANSWER)?;
    let host = serde_json::json!({ "left_ms": left.as_millis(), "back_ms": back.as_millis() });
    told(cx, name, &host, times)
}

/// Leave the board to the next user behind a start that is the first of its row.
pub fn end_well(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(End(Way::Restart), ANSWER)?;
    cx.leaves_its_boot(Duration::from_secs(5))?;
    cx.follow_restart().map(|_| ())
}
