//! A level's task between the handlers and the executor: its waits by its own timer, and its restart.

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_timer_facts::{
    DisabledPend, LEVEL_WAITS, LevelRestart, LevelRestarted, LevelWait, LevelWaited, WaitSample,
    Withdraw,
};

use crate::ANSWER;

/// The waits asked, in microseconds, and how many requests of each: a hundred waits and more.
const WAITS: [u32; 4] = [10, 100, 1_000, 10_000];
const REQUESTS: usize = 100_usize.div_ceil(LEVEL_WAITS);
/// The control's waits.
const CONTROL_MICROS: u32 = 10_000;
const CONTROL_REQUESTS: usize = 2;
/// The waits after each restart: one request.
const BEHIND_A_RESTART_MICROS: u32 = 100;
/// The restarts before the control.
const RESTARTS: usize = 10;

/// `requests` full requests for waits of `micros`, recorded as `name`.
fn waits(
    cx: &mut Cx<'_>,
    name: String,
    (micros, withdraw): (u32, Withdraw),
    requests: usize,
) -> Result<Vec<WaitSample>, Failure> {
    let mut samples = Vec::new();
    for _ in 0..requests {
        let asked = LevelWait {
            micros,
            count: u8::try_from(LEVEL_WAITS).unwrap_or(u8::MAX),
            withdraw,
        };
        match cx.call(asked, ANSWER)? {
            LevelWaited::Waited(waits) if waits.len() == LEVEL_WAITS => samples.extend(waits),
            other => return Err(Failure::Fail(format!("{name}: {other:?}"))),
        }
    }
    cx.measure(name, serde_json::to_value(&samples).unwrap_or_default());
    Ok(samples)
}

/// No wait shorter than asked by the system timer's clock, and in each as many alarms as `alarms`.
pub(crate) fn as_asked(samples: &[WaitSample], micros: u32, alarms: u32) -> Result<(), String> {
    match samples
        .iter()
        .find(|wait| wait.systimer_micros < micros || wait.alarms != alarms)
    {
        Some(wait) => Err(format!(
            "a wait of {micros} us with {alarms} alarms took {wait:?}"
        )),
        None => Ok(()),
    }
}

pub(crate) fn level_wait(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let alone = WAITS.map(|micros| (format!("alone/{micros}"), micros, Withdraw::Alone, 1));
    let control = [
        ("kept", Withdraw::Kept, 2),
        ("dropped", Withdraw::Dropped, 1),
    ]
    .map(|(name, withdraw, alarms)| (name.to_owned(), CONTROL_MICROS, withdraw, alarms));
    let mut refuted = Vec::new();
    for (name, micros, withdraw, alarms) in alone.into_iter().chain(control) {
        let requests = match withdraw {
            Withdraw::Alone => REQUESTS,
            Withdraw::Kept | Withdraw::Dropped => CONTROL_REQUESTS,
        };
        let samples = waits(
            cx,
            format!("level-wait/{name}"),
            (micros, withdraw),
            requests,
        )?;
        refuted.extend(as_asked(&samples, micros, alarms).err());
    }
    check(refuted.is_empty(), refuted.join("; "))
}

/// The late pend polls nothing, and the start polls once, or twice where a pend stood as the line was opened.
pub(crate) fn restarted(answer: LevelRestarted, disabled: DisabledPend) -> Result<(), String> {
    let polls = match disabled {
        DisabledPend::Without => 1,
        DisabledPend::With => 2,
    };
    let expected = LevelRestarted::Restarted {
        late_polls: 0,
        start_polls: polls,
    };
    if answer == expected {
        Ok(())
    } else {
        Err(format!("a restart {disabled:?} a pend: {answer:?}"))
    }
}

pub(crate) fn level_restart(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut refuted = Vec::new();
    let rounds = std::iter::repeat_n(DisabledPend::Without, RESTARTS).chain([DisabledPend::With]);
    for (round, disabled) in rounds.enumerate() {
        let answer = cx.call(LevelRestart { disabled }, ANSWER)?;
        cx.measure(
            format!("level-restart/{round}"),
            serde_json::to_value(answer).unwrap_or_default(),
        );
        refuted.extend(restarted(answer, disabled).err());
        let samples = waits(
            cx,
            format!("level-restart/{round}/waits"),
            (BEHIND_A_RESTART_MICROS, Withdraw::Alone),
            1,
        )?;
        refuted.extend(as_asked(&samples, BEHIND_A_RESTART_MICROS, 1).err());
    }
    check(refuted.is_empty(), refuted.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(systimer_micros: u32, alarms: u32) -> WaitSample {
        WaitSample {
            systimer_micros,
            alarms,
            ..WaitSample::default()
        }
    }

    #[test]
    fn a_wait_shorter_than_asked_or_with_other_alarms_is_refuted() {
        assert!(as_asked(&[wait(100, 1), wait(130, 1)], 100, 1).is_ok());
        assert!(as_asked(&[wait(130, 1), wait(99, 1)], 100, 1).is_err());
        assert!(as_asked(&[wait(100, 2)], 100, 1).is_err());
        assert!(as_asked(&[wait(100, 1)], 100, 2).is_err());
    }

    #[test]
    fn a_restart_polls_once_its_control_twice_and_a_late_pend_never() {
        let polled = |late_polls, start_polls| LevelRestarted::Restarted {
            late_polls,
            start_polls,
        };
        assert!(restarted(polled(0, 1), DisabledPend::Without).is_ok());
        assert!(restarted(polled(0, 2), DisabledPend::With).is_ok());
        assert!(restarted(polled(0, 2), DisabledPend::Without).is_err());
        assert!(restarted(polled(0, 1), DisabledPend::With).is_err());
        assert!(restarted(polled(1, 1), DisabledPend::Without).is_err());
    }
}
