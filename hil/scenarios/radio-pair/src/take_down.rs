//! `take-down` (`tasks/467`) and `warm-reset` (`tasks/468`): the PHY's
//! take-down on the receiver, from RF open, from RF closed, after a wake
//! made to fail, and after a wake or a registration let go at moments
//! spread over its healthy length; each followed by the words read after
//! it against the first take-down's (one known image), a registration
//! again and traffic. Then resets with the radio up, each followed by a
//! registration and traffic; the next boot's cold words against those
//! after a reset of the board are a record. Every registration's polls and
//! time are kept beside the boot's first: a difference is the sign that
//! the take leaves something out.

use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, Burst, Bursted, Expect, Expecting, PowerPoint, Record,
    Resetting, TakeDown, TakeDownKind, TakenDown, To, WarmReset, WarmResetKind, Window, Windowed,
    Written,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_sender, target};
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

/// How a kind's take-down is judged (`tasks/467`, `tasks/471`): the close's
/// analog control written by the healthy ends, missed by the wake made to
/// fail, only reported after an operation let go; the words after it equal
/// the first take-down's in every kind.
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
        return Err(format!(
            "{kind:?}: {differ} words differ from the first take-down's"
        ));
    }
    Ok(())
}

/// A registration's length: its future's polls and its time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
struct Registration {
    polls: u32,
    micros: u32,
}

/// `now` beside the boot's `first` registration; `None` when the polls are
/// the same. The time is kept, never compared exactly: it varies with the
/// executor's turns.
fn as_first(first: Registration, now: Registration) -> Option<serde_json::Value> {
    (first.polls != now.polls).then(|| serde_json::json!({ "first": first, "now": now }))
}

/// The receiver brought up: its station and its registration.
fn brought(cx: &mut Cx<'_>) -> Result<Result<([u8; 6], Registration), String>, Failure> {
    Ok(match cx.device(RECEIVER)?.call(BringUp, BRING_UP)? {
        BroughtUp::Up {
            station,
            register_polls,
            register_micros,
            ..
        } => Ok((
            station,
            Registration {
                polls: register_polls,
                micros: register_micros,
            },
        )),
        other => Err(format!("bring-up: {other:?}")),
    })
}

/// The receiver on a fresh boot, brought up and told its sender: its
/// station and the boot's first registration.
fn fresh_receiver(cx: &mut Cx<'_>, sender: [u8; 6]) -> Result<([u8; 6], Registration), Failure> {
    cx.device(RECEIVER)?.reset()?;
    let up = brought(cx)?.map_err(|reason| Failure::Fail(format!("receiver: {reason}")))?;
    match cx.device(RECEIVER)?.call(Expect { sender }, STEP)? {
        Expecting::Expecting => Ok(up),
        other => Err(Failure::Fail(format!("receiver: expect: {other:?}"))),
    }
}

/// The receiver registered again and told its sender, then the sender's
/// frames in a window: every frame the receiver acknowledged given.
fn again(cx: &mut Cx<'_>, sender: [u8; 6]) -> Result<Result<Registration, String>, Failure> {
    let registration = match brought(cx)? {
        Ok((_, registration)) => registration,
        Err(reason) => return Ok(Err(reason)),
    };
    match cx.device(RECEIVER)?.call(Expect { sender }, STEP)? {
        Expecting::Expecting => {}
        other => return Ok(Err(format!("expect: {other:?}"))),
    }
    Ok(traffic(cx)?.map(|()| registration))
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
/// The words after the first take-down are the image every later one is
/// judged against.
struct One {
    sample: serde_json::Value,
    verdict: Result<Registration, String>,
    words: Option<Vec<service::Reading>>,
}

fn one(
    cx: &mut Cx<'_>,
    kind: TakeDownKind,
    image: Option<&[service::Reading]>,
    first: Registration,
    sender: [u8; 6],
) -> Result<One, Failure> {
    let taken = cx.device(RECEIVER)?.call(TakeDown { kind }, BRING_UP)?;
    let (words, differs) = match taken {
        TakenDown::Down { .. } => {
            let words = snapshot(cx, RECEIVER, Snapshot::Power(PowerPoint::TakenDown))?;
            let differs = image.map(|image| differ(&words, image)).unwrap_or_default();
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
        "words": words.as_ref().map(Vec::len),
        "next": next,
        "as_first": next.as_ref().ok().and_then(|now| as_first(first, *now)),
    });
    if let Err(reason) = &next {
        verdict = verdict.and(Err(format!("{kind:?}: next: {reason}")));
    }
    Ok(One {
        sample,
        verdict: verdict.and(next),
        words,
    })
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
    let (receiver, first_registration) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let first = traffic(cx)?;
    keep(cx, RECEIVER, "take-down-first-traffic", &first);
    keep(
        cx,
        RECEIVER,
        "take-down-first-registration",
        &first_registration,
    );
    let mut book = Book::new(first_registration);
    for kind in [
        TakeDownKind::FromOpen,
        TakeDownKind::FromClosed,
        TakeDownKind::FailedWake,
    ] {
        for _ in 0..RUNS {
            book.run(cx, kind, sender)?;
        }
    }
    let measured = book.run(cx, TakeDownKind::MeasureWake, sender)?;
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
                sender,
            )?;
        }
    } else {
        book.failed
            .push("no healthy registration counted".to_owned());
    }
    keep(cx, RECEIVER, "take-down", &book.samples);
    keep(cx, RECEIVER, "take-down-image", &book.image);
    keep(cx, RECEIVER, "take-down-not-as-first", &book.not_as_first);
    if let Err(reason) = first {
        book.failed.push(format!("the first traffic: {reason}"));
    }
    if book.failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(book.failed.join("; ")))
    }
}

/// The take-down case's samples and failures, the first take-down's words
/// (the image), the boot's first registration and the polls of the last
/// healthy one, over which a registration let go is swept.
struct Book {
    samples: Vec<serde_json::Value>,
    failed: Vec<String>,
    image: Option<Vec<service::Reading>>,
    first: Registration,
    register_polls: Option<u32>,
    not_as_first: u32,
}

impl Book {
    fn new(first: Registration) -> Self {
        Self {
            samples: Vec::new(),
            failed: Vec::new(),
            image: None,
            first,
            register_polls: Some(first.polls),
            not_as_first: 0,
        }
    }

    /// One take-down of `kind`, kept; what it answered.
    fn run(
        &mut self,
        cx: &mut Cx<'_>,
        kind: TakeDownKind,
        sender: [u8; 6],
    ) -> Result<Option<serde_json::Value>, Failure> {
        let One {
            sample,
            verdict,
            words,
        } = one(cx, kind, self.image.as_deref(), self.first, sender)?;
        match verdict {
            Ok(registration) => {
                self.register_polls = Some(registration.polls);
                if as_first(self.first, registration).is_some() {
                    self.not_as_first = self.not_as_first.saturating_add(1);
                }
            }
            Err(reason) => self.failed.push(reason),
        }
        if self.image.is_none() {
            self.image = words;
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
    first: Registration,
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
        "as_first": next.as_ref().ok().and_then(|now| as_first(first, *now)),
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
    let (receiver, first) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let cold = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    keep(cx, RECEIVER, "warm-reset-cold", &cold);
    keep(cx, RECEIVER, "warm-reset-first-registration", &first);
    let (mut samples, mut failed) = (Vec::new(), Vec::new());
    let kinds = (0..SOFTWARE_RESETS)
        .map(|_| WarmResetKind::Software)
        .chain([WarmResetKind::Watchdog]);
    for kind in kinds {
        let (sample, verdict) = reset_once(cx, kind, &cold, first, sender)?;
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
    fn a_registration_is_as_the_first_when_its_polls_are_the_first_s() {
        let first = Registration {
            polls: 40,
            micros: 900_000,
        };
        let slower = Registration {
            polls: 40,
            micros: 950_000,
        };
        assert_eq!(
            as_first(first, slower),
            None,
            "the time is kept, not compared"
        );
        let more = Registration {
            polls: 41,
            micros: 900_000,
        };
        assert!(as_first(first, more).is_some());
    }

    #[test]
    fn the_moments_spread_over_the_operation_inside_it() {
        let moments: Vec<u32> = (0..MOMENTS).map(|at| moment(110, at)).collect();
        assert_eq!(moments, [10, 20, 30, 40, 50, 60, 70, 80, 90, 100]);
        assert!((0..MOMENTS).all(|at| moment(3, at) >= 1 && moment(3, at) < 3));
        assert!((0..MOMENTS).all(|at| moment(0, at) == 1));
    }
}
