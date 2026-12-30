//! The radio level's task waits on its own timer: a wait through the alarm's
//! pend, before the bring-up. Each wait is read on the system timer's clock,
//! which judges it, and on the hart's cycle counter, which is recorded beside
//! it; the latency from the alarm's handler to the task's next statement is
//! kept. The control of the timer's one deadline: a shorter wait kept gives
//! two alarms, a shorter wait let go before its deadline gives one.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    IdleSpan, LEVEL_WAITS, LevelWait, LevelWaited, WaitSample, Withdraw,
};

use crate::{RECEIVER, STEP, keep};

/// The waits asked, in microseconds, and how many of each.
const WAITS: [u32; 4] = [10, 100, 1_000, 10_000];
const EACH: usize = 100;
/// The control's waits.
const CONTROL_MICROS: u32 = 10_000;
const CONTROL_EACH: usize = 10;

/// `count` waits of `micros` with `withdraw`, page by page, each page kept
/// when it is answered.
fn waits(
    cx: &mut Cx<'_>,
    name: &str,
    micros: u32,
    count: usize,
    withdraw: Withdraw,
) -> Result<Vec<WaitSample>, Failure> {
    let mut samples = Vec::new();
    let mut page = 0_u32;
    // Hart 0's idle account over the series, the pages' spans added.
    let mut idle: Option<IdleSpan> = None;
    while samples.len() < count {
        let ask = count.saturating_sub(samples.len()).min(LEVEL_WAITS);
        let answer = cx.device(RECEIVER)?.call(
            LevelWait {
                micros,
                count: u8::try_from(ask).unwrap_or(u8::MAX),
                withdraw,
            },
            STEP,
        )?;
        keep(cx, RECEIVER, &format!("level-wait/{name}/{page}"), &answer);
        match answer {
            LevelWaited::Waited {
                waits, idle: span, ..
            } if !waits.is_empty() => {
                samples.extend(waits);
                idle = match (idle, span) {
                    (None, span) => span,
                    (Some(sum), Some(span)) => Some(IdleSpan {
                        wakes: sum.wakes.saturating_add(span.wakes),
                        micros: sum.micros.saturating_add(span.micros),
                    }),
                    (Some(sum), None) => Some(sum),
                };
            }
            other => return Err(Failure::Fail(format!("receiver: level wait: {other:?}"))),
        }
        page = page.saturating_add(1);
    }
    keep(cx, RECEIVER, &format!("level-wait/{name}/idle"), &idle);
    Ok(samples)
}

/// The verdict of one kind of wait: none shorter than asked by the system
/// timer, and the alarms each wait took.
fn verdict(samples: &[WaitSample], micros: u32, alarms: u32) -> Result<(), String> {
    if let Some(short) = samples.iter().find(|wait| wait.systimer_micros < micros) {
        return Err(format!("a wait of {micros} µs ended after {short:?}"));
    }
    if let Some(other) = samples.iter().find(|wait| wait.alarms != alarms) {
        return Err(format!(
            "a wait of {micros} µs took {other:?}, not {alarms} alarms"
        ));
    }
    Ok(())
}

pub(crate) fn level_wait(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut refuted = Vec::new();
    for micros in WAITS {
        let samples = waits(cx, &format!("{micros}"), micros, EACH, Withdraw::Alone)?;
        if let Err(reason) = verdict(&samples, micros, 1) {
            refuted.push(reason);
        }
    }
    let kept = waits(cx, "kept", CONTROL_MICROS, CONTROL_EACH, Withdraw::Kept)?;
    if let Err(reason) = verdict(&kept, CONTROL_MICROS, 2) {
        refuted.push(format!("kept: {reason}"));
    }
    let dropped = waits(
        cx,
        "dropped",
        CONTROL_MICROS,
        CONTROL_EACH,
        Withdraw::Dropped,
    )?;
    if let Err(reason) = verdict(&dropped, CONTROL_MICROS, 1) {
        refuted.push(format!("dropped: {reason}"));
    }
    if refuted.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(refuted.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(systimer_micros: u32, alarms: u32) -> WaitSample {
        WaitSample {
            systimer_micros,
            cycles: 0,
            alarm_to_poll_cycles: Some(0),
            alarms,
        }
    }

    #[test]
    fn a_wait_shorter_than_asked_or_with_other_alarms_is_refuted() {
        assert!(verdict(&[wait(100, 1), wait(130, 1)], 100, 1).is_ok());
        assert!(verdict(&[wait(99, 1)], 100, 1).is_err());
        assert!(verdict(&[wait(100, 2)], 100, 1).is_err());
        assert!(verdict(&[wait(100, 1)], 100, 2).is_err());
    }
}
