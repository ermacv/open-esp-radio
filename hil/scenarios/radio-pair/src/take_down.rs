//! `take-down` (`tasks/467`) and `warm-reset` (`tasks/468`): the PHY's
//! take-down on the receiver, from RF open, from RF closed, after a wake
//! made to fail, and after a wake or a registration let go at moments
//! spread over its healthy length; each followed by the words read after
//! it against the boot's cold words, a registration again and traffic.
//! Then resets with the radio up, and the next boot's cold words against
//! those after a reset of the board.

use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, Burst, Bursted, Expect, Expecting, PowerPoint, Record,
    Resetting, TakeDown, TakeDownKind, TakenDown, To, WarmReset, WarmResetKind, Window, Windowed,
    Written,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, target};
use crate::ring_full::{burst_bound, went_on};
use crate::{BRING_UP, RECEIVER, SENDER, STEP, Snapshot, differ, keep, snapshot, within};

/// Each healthy kind's runs, and the moments a let-go operation is swept
/// over.
const RUNS: u32 = 10;
const MOMENTS: u32 = 10;
/// The traffic after each registration: as `ring-full`'s window.
const WINDOW_MS: u32 = 500;
const FRAMES: u16 = 200;
const LENGTH: u16 = 100;
/// The software resets, then one by the watchdog.
const SOFTWARE_RESETS: u32 = 3;

/// The `moment`-th of [`MOMENTS`] polls spread over an operation of
/// `polls` polls: from its first poll to its last but one.
fn moment(polls: u32, moment: u32) -> u32 {
    let at = u64::from(polls.max(1))
        .saturating_mul(u64::from(moment.saturating_add(1)))
        .checked_div(u64::from(MOMENTS.saturating_add(1)))
        .unwrap_or(0);
    u32::try_from(at).unwrap_or(u32::MAX).max(1)
}

/// How a kind's take-down is judged (`tasks/467`): the close's analog
/// control written by the healthy ends, missed by the wake made to fail,
/// only reported after an operation let go; the words after it equal the
/// cold words in every kind.
fn judged(kind: TakeDownKind, taken: &TakenDown, differ: usize) -> Result<(), String> {
    let TakenDown::Down { record, .. } = taken else {
        return Err(format!("{kind:?}: {taken:?}"));
    };
    let control = record.map(|record| record.close_control);
    let expected = match kind {
        TakeDownKind::FromOpen | TakeDownKind::FromClosed | TakeDownKind::MeasureWake => {
            Some(Written::Made)
        }
        TakeDownKind::FailedWake => Some(Written::Missed),
        TakeDownKind::LetGoWake { .. } | TakeDownKind::LetGoRegistration { .. } => None,
    };
    if let Some(expected) = expected
        && control != Some(expected)
    {
        return Err(format!(
            "{kind:?}: the close's control {control:?}, not {expected:?}"
        ));
    }
    if differ != 0 {
        return Err(format!("{kind:?}: {differ} words differ from cold"));
    }
    Ok(())
}

/// The receiver registered again and told its sender, then the sender's
/// frames in a window: every frame the receiver acknowledged given.
fn again(cx: &mut Cx<'_>, sender: [u8; 6]) -> Result<Result<u32, String>, Failure> {
    let receiver = cx.device(RECEIVER)?;
    let polls = match receiver.call(BringUp, BRING_UP)? {
        BroughtUp::Up { register_polls, .. } => register_polls,
        other => return Ok(Err(format!("bring-up: {other:?}"))),
    };
    match receiver.call(Expect { sender }, STEP)? {
        Expecting::Expecting => {}
        other => return Ok(Err(format!("expect: {other:?}"))),
    }
    Ok(traffic(cx)?.map(|()| polls))
}

/// The sender's frames to the receiver in one window.
fn traffic(cx: &mut Cx<'_>) -> Result<Result<(), String>, Failure> {
    let posted = cx.device(SENDER)?.post(Burst {
        to: To::Receiver { length: LENGTH },
        frames: FRAMES,
        gap_micros: 0,
    })?;
    let windowed = cx.device(RECEIVER)?.call(
        Window {
            millis: WINDOW_MS,
            record: Record::Counts,
        },
        within(WINDOW_MS),
    )?;
    let frames: Bursted = cx.device(SENDER)?.wait(posted, burst_bound(FRAMES))?;
    Ok(match (&windowed, frames) {
        (Windowed::Counted { counts, .. }, Bursted::Sent { acknowledged, .. }) => {
            went_on(counts, acknowledged)
        }
        (windowed, frames) => Err(format!("{windowed:?}, {frames:?}")),
    })
}

/// One take-down of `kind`, the words after it, a registration again and
/// traffic; its sample and its verdict.
fn one(
    cx: &mut Cx<'_>,
    kind: TakeDownKind,
    cold: &[service::Reading],
    sender: [u8; 6],
) -> Result<(serde_json::Value, Result<u32, String>), Failure> {
    let taken = cx.device(RECEIVER)?.call(TakeDown { kind }, BRING_UP)?;
    let (words, differs) = match taken {
        TakenDown::Down { .. } => {
            let words = snapshot(cx, RECEIVER, Snapshot::Power(PowerPoint::TakenDown))?;
            let differs = differ(&words, cold);
            (Some(words), differs)
        }
        _ => (None, Vec::new()),
    };
    let mut verdict = judged(kind, &taken, differs.len());
    let next = if matches!(taken, TakenDown::Down { .. }) {
        again(cx, sender)?
    } else {
        Err("not taken down".to_owned())
    };
    let sample = serde_json::json!({
        "kind": kind,
        "taken": taken,
        "differ": differs,
        "words": words.map(|words| words.len()),
        "next": next,
    });
    if let Err(reason) = &next {
        verdict = verdict.and(Err(format!("{kind:?}: next: {reason}")));
    }
    Ok((sample, verdict.and(next)))
}

/// The polls a healthy wake takes, measured once.
fn wake_polls(taken: &TakenDown) -> Option<u32> {
    match taken {
        TakenDown::Down {
            polls,
            finished: true,
            ..
        } => Some(*polls),
        _ => None,
    }
}

pub(crate) fn take_down(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let cold = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    let first = traffic(cx)?;
    keep(cx, RECEIVER, "take-down-first-traffic", &first);
    let mut book = Book::default();
    for kind in [
        TakeDownKind::FromOpen,
        TakeDownKind::FromClosed,
        TakeDownKind::FailedWake,
    ] {
        for _ in 0..RUNS {
            book.run(cx, kind, &cold, sender)?;
        }
    }
    let measured = book.run(cx, TakeDownKind::MeasureWake, &cold, sender)?;
    let wake = measured
        .and_then(|taken| serde_json::from_value::<TakenDown>(taken).ok())
        .as_ref()
        .and_then(wake_polls);
    keep(cx, RECEIVER, "take-down-wake-polls", &wake);
    keep(
        cx,
        RECEIVER,
        "take-down-register-polls",
        &book.register_polls,
    );
    if let Some(wake) = wake {
        for at in 0..MOMENTS {
            book.run(
                cx,
                TakeDownKind::LetGoWake {
                    polls: moment(wake, at),
                },
                &cold,
                sender,
            )?;
        }
    } else {
        book.failed.push("no healthy wake measured".to_owned());
    }
    if let Some(register) = book.register_polls {
        for at in 0..MOMENTS {
            book.run(
                cx,
                TakeDownKind::LetGoRegistration {
                    polls: moment(register, at),
                },
                &cold,
                sender,
            )?;
        }
    } else {
        book.failed
            .push("no healthy registration counted".to_owned());
    }
    keep(cx, RECEIVER, "take-down", &book.samples);
    if let Err(reason) = first {
        book.failed.push(format!("the first traffic: {reason}"));
    }
    if book.failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(book.failed.join("; ")))
    }
}

/// The take-down case's samples and failures, and the polls of the last
/// healthy registration, over which a registration let go is swept.
#[derive(Default)]
struct Book {
    samples: Vec<serde_json::Value>,
    failed: Vec<String>,
    register_polls: Option<u32>,
}

impl Book {
    /// One take-down of `kind`, kept; what it answered.
    fn run(
        &mut self,
        cx: &mut Cx<'_>,
        kind: TakeDownKind,
        cold: &[service::Reading],
        sender: [u8; 6],
    ) -> Result<Option<serde_json::Value>, Failure> {
        let (sample, verdict) = one(cx, kind, cold, sender)?;
        match verdict {
            Ok(polls) => self.register_polls = Some(polls),
            Err(reason) => self.failed.push(reason),
        }
        let taken = sample.get("taken").cloned();
        self.samples.push(sample);
        Ok(taken)
    }
}

/// A reset with the radio up as `kind` asks, the new boot followed; its
/// cold words against `cold` and a registration again.
fn reset_once(
    cx: &mut Cx<'_>,
    kind: WarmResetKind,
    cold: &[service::Reading],
    sender: [u8; 6],
) -> Result<(serde_json::Value, Result<(), String>), Failure> {
    let receiver = cx.device(RECEIVER)?;
    match receiver.call(WarmReset { kind }, STEP)? {
        Resetting::Resetting => {}
        other => {
            return Ok((
                serde_json::json!({ "kind": kind, "answer": other }),
                Err(format!("{kind:?}: {other:?}")),
            ));
        }
    }
    receiver.follow_restart()?;
    let warm = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    let differs = differ(&warm, cold);
    let next = again(cx, sender)?;
    let sample = serde_json::json!({
        "kind": kind,
        "differ": differs,
        "next": next,
    });
    Ok((
        sample,
        next.map(|_| ())
            .map_err(|reason| format!("{kind:?}: next: {reason}")),
    ))
}

/// `warm-reset` (`tasks/468`): whether the registration's own fields
/// survive a reset. Its pass is that every reset was followed and the
/// registration after it carried traffic; the words that differ from the
/// cold words after the board's reset are its measure.
pub(crate) fn warm_reset(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let cold = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    keep(cx, RECEIVER, "warm-reset-cold", &cold);
    let (mut samples, mut failed) = (Vec::new(), Vec::new());
    let kinds = (0..SOFTWARE_RESETS)
        .map(|_| WarmResetKind::Software)
        .chain([WarmResetKind::Watchdog]);
    for kind in kinds {
        let (sample, verdict) = reset_once(cx, kind, &cold, sender)?;
        samples.push(sample);
        if let Err(reason) = verdict {
            failed.push(reason);
        }
    }
    keep(cx, RECEIVER, "warm-reset", &samples);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(close_control: Written) -> TakenDown {
        TakenDown::Down {
            record: Some(service::TakeDownRecord {
                close_control,
                bluetooth_restore: Written::NotNeeded,
            }),
            cycles: 1,
            polls: 0,
            finished: true,
        }
    }

    #[test]
    fn the_healthy_ends_write_the_close_s_control_and_a_failed_wake_misses_it() {
        assert_eq!(
            judged(TakeDownKind::FromOpen, &down(Written::Made), 0),
            Ok(())
        );
        assert_eq!(
            judged(TakeDownKind::FromClosed, &down(Written::Made), 0),
            Ok(())
        );
        assert!(judged(TakeDownKind::FromOpen, &down(Written::Missed), 0).is_err());
        assert_eq!(
            judged(TakeDownKind::FailedWake, &down(Written::Missed), 0),
            Ok(())
        );
        assert!(judged(TakeDownKind::FailedWake, &down(Written::Made), 0).is_err());
    }

    #[test]
    fn a_let_go_operation_s_control_is_only_reported() {
        for written in [Written::Made, Written::Missed, Written::NotNeeded] {
            assert_eq!(
                judged(TakeDownKind::LetGoWake { polls: 3 }, &down(written), 0),
                Ok(())
            );
            assert_eq!(
                judged(
                    TakeDownKind::LetGoRegistration { polls: 3 },
                    &down(written),
                    0
                ),
                Ok(())
            );
        }
    }

    #[test]
    fn every_kind_fails_when_a_word_differs_from_cold() {
        for kind in [
            TakeDownKind::FromOpen,
            TakeDownKind::FailedWake,
            TakeDownKind::LetGoWake { polls: 1 },
        ] {
            let written = match kind {
                TakeDownKind::FailedWake => Written::Missed,
                _ => Written::Made,
            };
            assert!(judged(kind, &down(written), 1).is_err());
        }
    }

    #[test]
    fn a_take_down_not_answered_down_fails() {
        let refused = TakenDown::Refused(service::Refusal::Down);
        assert!(judged(TakeDownKind::FromOpen, &refused, 0).is_err());
    }

    #[test]
    fn the_moments_spread_over_the_operation_inside_it() {
        let moments: Vec<u32> = (0..MOMENTS).map(|at| moment(110, at)).collect();
        assert_eq!(moments, [10, 20, 30, 40, 50, 60, 70, 80, 90, 100]);
        assert!((0..MOMENTS).all(|at| moment(3, at) >= 1 && moment(3, at) < 3));
        assert!((0..MOMENTS).all(|at| moment(0, at) == 1));
    }
}
