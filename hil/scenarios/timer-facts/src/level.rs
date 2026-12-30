//! A level's task between the handlers and the executor: its waits by its own timer, and its restart.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_timer_facts::{
    DisabledPend, LEVEL_WAITS, LevelRestart, LevelRestarted, LevelWait, LevelWaited, WaitSample,
    Withdraw,
};

use crate::ANSWER;

/// The waits asked, and how many requests of each: a hundred waits and more.
const WAITS: [Duration; 4] = [
    Duration::from_micros(10),
    Duration::from_micros(100),
    Duration::from_millis(1),
    Duration::from_millis(10),
];
const REQUESTS: usize = 100_usize.div_ceil(LEVEL_WAITS);
/// The control's waits.
const CONTROL: Duration = Duration::from_millis(10);
const CONTROL_REQUESTS: usize = 2;
/// The waits after each restart: one request.
const BEHIND_A_RESTART: Duration = Duration::from_micros(100);
/// The restarts of each kind.
const RESTARTS: usize = 10;

/// `requests` full requests for waits of `wait`, recorded as `name`.
fn waits(
    cx: &mut Cx<'_>,
    name: String,
    (wait, withdraw): (Duration, Withdraw),
    requests: usize,
) -> Result<Vec<WaitSample>, Failure> {
    let micros = u32::try_from(wait.as_micros())
        .map_err(|_| Failure::Defect(format!("{name}: no request asks for {wait:?}")))?;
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
pub(crate) fn as_asked(samples: &[WaitSample], asked: Duration, alarms: u32) -> Result<(), String> {
    let took = |wait: &WaitSample| Duration::from_micros(wait.systimer_micros.into());
    match samples
        .iter()
        .find(|wait| took(wait) < asked || wait.alarms != alarms)
    {
        Some(wait) => Err(format!(
            "a wait of {asked:?} with {alarms} alarms took {wait:?}"
        )),
        None => Ok(()),
    }
}

pub(crate) fn level_wait(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let alone = WAITS.map(|wait| {
        let name = format!("alone/{}", wait.as_micros());
        (name, wait, Withdraw::Alone, 1)
    });
    let control = [
        ("kept", Withdraw::Kept, 2),
        ("dropped", Withdraw::Dropped, 1),
    ]
    .map(|(name, withdraw, alarms)| (name.to_owned(), CONTROL, withdraw, alarms));
    let mut refuted = Vec::new();
    for (name, wait, withdraw, alarms) in alone.into_iter().chain(control) {
        let requests = match withdraw {
            Withdraw::Alone => REQUESTS,
            Withdraw::Kept | Withdraw::Dropped => CONTROL_REQUESTS,
        };
        let samples = waits(cx, format!("level-wait/{name}"), (wait, withdraw), requests)?;
        refuted.extend(as_asked(&samples, wait, alarms).err());
    }
    check(refuted.is_empty(), refuted.join("; "))
}

/// The late pend polls nothing, and the start polls once, whether a pend was stored while the line was closed or not.
pub(crate) fn restarted(answer: LevelRestarted, disabled: DisabledPend) -> Result<(), String> {
    let expected = LevelRestarted::Restarted {
        late_polls: 0,
        start_polls: 1,
    };
    if answer == expected {
        Ok(())
    } else {
        Err(format!("a restart {disabled:?} a pend: {answer:?}"))
    }
}

pub(crate) fn level_restart(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut refuted = Vec::new();
    let rounds = [DisabledPend::Without, DisabledPend::With]
        .into_iter()
        .flat_map(|disabled| std::iter::repeat_n(disabled, RESTARTS));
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
            (BEHIND_A_RESTART, Withdraw::Alone),
            1,
        )?;
        refuted.extend(as_asked(&samples, BEHIND_A_RESTART, 1).err());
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
        assert!(as_asked(&[wait(100, 1), wait(130, 1)], BEHIND_A_RESTART, 1).is_ok());
        assert!(as_asked(&[wait(130, 1), wait(99, 1)], BEHIND_A_RESTART, 1).is_err());
        assert!(as_asked(&[wait(100, 2)], BEHIND_A_RESTART, 1).is_err());
        assert!(as_asked(&[wait(100, 1)], BEHIND_A_RESTART, 2).is_err());
    }

    #[test]
    fn a_restart_polls_once_and_a_late_pend_never() {
        let polled = |late_polls, start_polls| LevelRestarted::Restarted {
            late_polls,
            start_polls,
        };
        for disabled in [DisabledPend::Without, DisabledPend::With] {
            assert!(restarted(polled(0, 1), disabled).is_ok());
            assert!(restarted(polled(0, 2), disabled).is_err());
            assert!(restarted(polled(1, 1), disabled).is_err());
        }
    }
}
