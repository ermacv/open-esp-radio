//! The console taken off USB and put back, under the program and over a restart.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure, SaidLine, SaidValue};
use oer_hil_services_last_boot::{
    AskConsole, Console, End, Failure as Fails, Found, LeaveUsb, PANICKED, REFUSED, SayWell, Way,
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

/// What a start says of the one before that refused.
///
/// SOURCE: `soc/espressif/family/platform/runtime/src/panic.rs`, `ended`.
const DID_NOT_COME_UP: &str = "start {} did not come up: {}";

/// Two starts refuse one after the other, each before its executor runs, so before anything
/// switched the console on. The second of them says of the first on the early writer, and is
/// heard on the console that the host has open.
pub fn is_heard_before_it_is_on(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(SayWell, ANSWER)?;
    // The start of the first that refuses: a start's frames have the low octet of its number.
    let first = cx.boot()?.start.wrapping_add(1);
    let before = cx.heard()?.len();
    cx.call(End(Way::RefusedStarts(2)), ANSWER)?;
    cx.leaves_its_boot(LEAVES)?;
    cx.follow_restart()?;
    let reason = SaidValue::Octets(REFUSED.as_bytes().to_vec());
    let heard = said_since(cx, before)?.any(|said| {
        said.format == DID_NOT_COME_UP && said.values == [start(first), reason.clone()]
    });
    is(cx, 1, Found::AsWanted)?;
    heard
        .then_some(())
        .ok_or_else(|| Failure::Fail(format!("no start said of the one before: {REFUSED}")))
}

/// The lines of a panic and of an exception in the start behind them, by how each begins.
///
/// SOURCE: `soc/espressif/family/platform/runtime/src/diagnostics.rs`, `panicked`, and
/// `trap.rs`, `report_exception`.
const PANIC: &str = "start {} ended by a panic on hart {} at ";
const EXCEPTION: &str = "start {} ended by an exception on hart {}: mcause={} ";
/// `mcause` of an illegal instruction in its lower twelve bits (RISC-V Privileged ISA).
const ILLEGAL_INSTRUCTION: u64 = 2;

/// The bound of an end at the first line. The program has no right to the chip's reset yet, so
/// the watchdog that its bootstrap handed on ends it, nine seconds later.
const GONE: Duration = Duration::from_secs(20);

/// A program fails at its first line, before it took anything over, once by a panic and once by
/// an exception. The start behind it tells how, by values, before its own console is on.
///
/// The watchdog resets the whole chip, which takes the console off USB, so the start behind it
/// may find nobody at its console. Then its record stays. That start hangs, which leaves no record
/// of its own and ends by the narrow reset, through which the console stays: the start after it is
/// heard, so the failure is told once in all, and not never.
pub fn tells_the_first_line(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for fails in [Fails::Panic, Fails::Exception] {
        cx.call(SayWell, ANSWER)?;
        let failed = start(cx.boot()?.start.wrapping_add(1));
        let before = cx.heard()?.len();
        cx.call(End(Way::AtTheFirstLine(fails)), ANSWER)?;
        let left = cx.leaves_its_boot(GONE)?;
        cx.follow_restart()?;
        cx.call(End(Way::Starved), ANSWER)?;
        cx.leaves_its_boot(GONE)?;
        cx.follow_restart()?;
        cx.measure(
            "ended-after",
            serde_json::json!({ "by": format!("{fails:?}"), "after_ms": left.as_millis() }),
        );
        let told = said_since(cx, before)?
            .filter(|said| said.values.first() == Some(&failed))
            .filter(|said| match fails {
                Fails::Panic => {
                    said.format.starts_with(PANIC)
                        && said.values.last()
                            == Some(&SaidValue::Octets(PANICKED.as_bytes().to_vec()))
                }
                Fails::Exception => {
                    said.format.starts_with(EXCEPTION)
                        && matches!(
                            said.values.as_slice(),
                            [_, SaidValue::Number(0), SaidValue::Number(cause), ..]
                                if cause & 0xfff == ILLEGAL_INSTRUCTION
                        )
                }
            })
            .count();
        if told != 1 {
            return Err(Failure::Fail(format!(
                "a start that failed by {fails:?} was told {told} times"
            )));
        }
    }
    Ok(())
}

/// The lines with values that the device said behind the first `before`.
pub fn said_since<'c>(
    cx: &'c mut Cx<'_>,
    before: usize,
) -> Result<impl Iterator<Item = &'c SaidLine>, Failure> {
    let heard = cx.heard()?.get(before..).unwrap_or_default();
    Ok(heard.iter().filter_map(|line| line.said.as_ref()))
}

/// The start whose number has the low octet `low`, as a line names it: each case begins behind
/// a power-on, which counts anew.
fn start(low: u8) -> SaidValue {
    SaidValue::Number(low.into())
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
