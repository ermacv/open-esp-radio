//! `take-down` (`tasks/467`, `tasks/471`, `tasks/473`): the PHY's
//! take-down on the receiver, from RF open, from RF closed, after a
//! registration made to fail (the analog-I²C master's gate closed after its
//! first poll) and after a registration let go at moments spread over its
//! healthy length; each followed by the words read after it against the
//! first take-down's (one known image), a registration again and traffic.
//! The image is kept beside the run's first cold snapshot, a true one only
//! after a power cycle, and the words that differ are reported. Every
//! registration's polls and time are kept as a record.

use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, Burst, Bursted, Expect, Expecting, PowerPoint, Record,
    TakeDown, TakeDownKind, TakenDown, To, Window, Windowed, Written,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_sender, target};
use crate::ring_full::{burst_bound, went_on};
use crate::{
    BRING_UP, FIRST_COLD, RECEIVER, SENDER, STEP, Snapshot, differ, keep, snapshot, within,
};

/// Each kind's runs, and the moments a let-go registration is swept over.
const RUNS: u32 = 10;
const MOMENTS: u32 = 10;
/// The traffic after each registration: as `ring-full`'s window.
const WINDOW_MS: u32 = 500;
const FRAMES: u16 = 200;
const LENGTH: u16 = 100;

/// The `moment`-th of [`MOMENTS`] polls spread over an operation of
/// `polls` polls: from its first poll to its last but one.
fn moment(polls: u32, moment: u32) -> u32 {
    let at = u64::from(polls.max(1))
        .saturating_mul(u64::from(moment.saturating_add(1)))
        .checked_div(u64::from(MOMENTS.saturating_add(1)))
        .unwrap_or(0);
    u32::try_from(at).unwrap_or(u32::MAX).max(1)
}

/// How a kind's take-down is judged: the close's analog control written by
/// the healthy ends, missed by the registration made to fail, only
/// reported after a registration let go; the words after it equal the
/// first take-down's in every kind.
fn judged(kind: TakeDownKind, taken: &TakenDown, differ: usize) -> Result<(), String> {
    let TakenDown::Down { record, .. } = taken else {
        return Err(format!("{kind:?}: {taken:?}"));
    };
    let control = record.map(|record| record.close_control);
    let expected = match kind {
        TakeDownKind::FromOpen | TakeDownKind::FromClosed => Some(Written::Made),
        TakeDownKind::FailedRegistration => Some(Written::Missed),
        TakeDownKind::LetGoRegistration { .. } => None,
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

/// A registration's length, a record: its future's polls and its time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
struct Registration {
    polls: u32,
    micros: u32,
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

/// One take-down's sample and verdict, and the words read after it: the
/// first take-down's are the image every later one is judged against.
struct One {
    sample: serde_json::Value,
    verdict: Result<Registration, String>,
    words: Option<Vec<service::Reading>>,
}

/// One take-down of `kind`, the words after it, a registration again and
/// traffic.
fn one(
    cx: &mut Cx<'_>,
    kind: TakeDownKind,
    image: Option<&[service::Reading]>,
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
        TakeDownKind::FailedRegistration,
    ] {
        for _ in 0..RUNS {
            book.run(cx, kind, sender)?;
        }
    }
    let register = book.register_polls;
    keep(cx, RECEIVER, "take-down-register-polls", &register);
    for at in 0..MOMENTS {
        book.run(
            cx,
            TakeDownKind::LetGoRegistration {
                polls: moment(register, at),
            },
            sender,
        )?;
    }
    keep(cx, RECEIVER, "take-down", &book.samples);
    keep(cx, RECEIVER, "take-down-image", &book.image);
    // The image beside the run's first cold snapshot: a record.
    let first_cold = FIRST_COLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let against = match (&book.image, &first_cold) {
        (Some(image), Some(cold)) => serde_json::json!(differ(image, cold)),
        _ => serde_json::json!("no image or no first cold snapshot"),
    };
    keep(cx, RECEIVER, "take-down-image-against-first-cold", &against);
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
/// (the image) and the polls of the last healthy registration, over which a
/// registration let go is swept.
struct Book {
    samples: Vec<serde_json::Value>,
    failed: Vec<String>,
    image: Option<Vec<service::Reading>>,
    register_polls: u32,
}

impl Book {
    fn new(first: Registration) -> Self {
        Self {
            samples: Vec::new(),
            failed: Vec::new(),
            image: None,
            register_polls: first.polls,
        }
    }

    /// One take-down of `kind`, kept.
    fn run(&mut self, cx: &mut Cx<'_>, kind: TakeDownKind, sender: [u8; 6]) -> Result<(), Failure> {
        let One {
            sample,
            verdict,
            words,
        } = one(cx, kind, self.image.as_deref(), sender)?;
        match verdict {
            Ok(registration) => self.register_polls = registration.polls,
            Err(reason) => self.failed.push(reason),
        }
        if self.image.is_none() {
            self.image = words;
        }
        self.samples.push(sample);
        Ok(())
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
    fn the_healthy_ends_write_the_close_s_control_and_a_failed_registration_misses_it() {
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
            judged(TakeDownKind::FailedRegistration, &down(Written::Missed), 0),
            Ok(())
        );
        assert!(judged(TakeDownKind::FailedRegistration, &down(Written::Made), 0).is_err());
    }

    #[test]
    fn a_let_go_registration_s_control_is_only_reported() {
        for written in [Written::Made, Written::Missed, Written::NotNeeded] {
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
    fn every_kind_fails_when_a_word_differs_from_the_first_take_down_s() {
        for kind in [
            TakeDownKind::FromOpen,
            TakeDownKind::FailedRegistration,
            TakeDownKind::LetGoRegistration { polls: 1 },
        ] {
            let written = match kind {
                TakeDownKind::FailedRegistration => Written::Missed,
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
