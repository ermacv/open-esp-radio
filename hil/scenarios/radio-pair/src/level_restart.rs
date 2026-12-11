//! The radio level's task ended before the bring-up, retired and started
//! again with what it gave back, ten times on each board in one boot, then
//! the control once. The owner counts the task's polls: a pend of the ended
//! line, still enabled, polls nothing; the start polls once. The control
//! stores a pend while the retired line is disabled: the enable finds it,
//! and the start polls twice. On the receiver, one request's waits of
//! 100 µs after each start show its timer back.

use oer_hil_services_radio_pair::{
    DisabledPend, LEVEL_WAITS, LevelRestart, LevelRestarted, LevelWait, LevelWaited, Withdraw,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::{RECEIVER, SENDER, STEP, keep};

/// The restarts a board takes before its control.
const ROUNDS: usize = 10;
/// The length of each wait after a start.
const WAIT_MICROS: u32 = 100;
/// The waits after a receiver's start: one request's worth, the most the
/// service answers at once, so that the count asked is the count answered.
/// The service's number fits a request's count, checked at build.
const WAITS: u8 = {
    let mut waits: u8 = 0;
    while (waits as usize) < LEVEL_WAITS {
        waits = match waits.checked_add(1) {
            Some(next) => next,
            None => panic!("one request's waits fit its count"),
        };
    }
    waits
};

/// One restart of `role`'s task, kept as `name`.
fn restart(
    cx: &mut Cx<'_>,
    role: &str,
    name: &str,
    disabled: DisabledPend,
) -> Result<(u32, u32), Failure> {
    let answer = cx.device(role)?.call(LevelRestart { disabled }, STEP)?;
    keep(cx, role, &format!("level-restart/{name}"), &answer);
    match answer {
        LevelRestarted::Restarted {
            late_polls,
            start_polls,
        } => Ok((late_polls, start_polls)),
        other @ LevelRestarted::Refused(_) => {
            Err(Failure::Fail(format!("{role}: level restart: {other:?}")))
        }
    }
}

/// The verdict of one restart: the late pend polls nothing, the start polls
/// as `disabled` says.
fn verdict(late: u32, start: u32, disabled: DisabledPend) -> Result<(), String> {
    let expected = match disabled {
        DisabledPend::Without => 1,
        DisabledPend::With => 2,
    };
    if late != 0 {
        return Err(format!("the ended line's pend polled {late} times"));
    }
    if start != expected {
        return Err(format!("the start polled {start} times, not {expected}"));
    }
    Ok(())
}

/// The receiver's waits after a start: none shorter than asked, one alarm
/// each.
fn waits_after(cx: &mut Cx<'_>, name: &str) -> Result<Result<(), String>, Failure> {
    let answer = cx.device(RECEIVER)?.call(
        LevelWait {
            micros: WAIT_MICROS,
            count: WAITS,
            withdraw: Withdraw::Alone,
        },
        STEP,
    )?;
    keep(
        cx,
        RECEIVER,
        &format!("level-restart/{name}/waits"),
        &answer,
    );
    let LevelWaited::Waited { waits, .. } = answer else {
        return Err(Failure::Fail(format!("receiver: level wait: {answer:?}")));
    };
    Ok(
        match waits
            .iter()
            .find(|wait| wait.systimer_micros < WAIT_MICROS || wait.alarms != 1)
        {
            Some(wait) => Err(format!("a wait after the start took {wait:?}")),
            None if waits.len() == LEVEL_WAITS => Ok(()),
            None => Err(format!("{} waits of {LEVEL_WAITS}", waits.len())),
        },
    )
}

/// `role`'s ten restarts and the control, each kept under `at` and judged;
/// on the receiver, the waits after each start.
pub(crate) fn rounds(
    cx: &mut Cx<'_>,
    role: &str,
    at: &str,
    refuted: &mut Vec<String>,
) -> Result<(), Failure> {
    let rounds = (0..ROUNDS)
        .map(|round| (format!("{at}{round}"), DisabledPend::Without))
        .chain([(format!("{at}control"), DisabledPend::With)]);
    for (name, disabled) in rounds {
        let (late, start) = restart(cx, role, &name, disabled)?;
        if let Err(reason) = verdict(late, start, disabled) {
            refuted.push(format!("{role} {name}: {reason}"));
        }
        if role == RECEIVER
            && let Err(reason) = waits_after(cx, &name)?
        {
            refuted.push(format!("{role} {name}: {reason}"));
        }
    }
    Ok(())
}

pub(crate) fn level_restart(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut refuted = Vec::new();
    for role in [RECEIVER, SENDER] {
        rounds(cx, role, "", &mut refuted)?;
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

    #[test]
    fn a_restart_polls_once_and_its_control_twice_and_a_late_pend_never() {
        assert!(verdict(0, 1, DisabledPend::Without).is_ok());
        assert!(verdict(0, 2, DisabledPend::With).is_ok());
        assert!(verdict(0, 2, DisabledPend::Without).is_err());
        assert!(verdict(0, 1, DisabledPend::With).is_err());
        assert!(verdict(1, 1, DisabledPend::Without).is_err());
    }
}
