//! `tracked`: the PHY's tracking passes under a MAC that runs. The
//! PHY is on the application's level and the port above it, so a pass is entered
//! by the port and runs while frames come. The light pass must lose nothing
//! but what the air loses without it; the
//! one that recalibrates turns the air off for a time, so frames may go
//! unacknowledged while it lasts, but none that was acknowledged is lost, the
//! ring does not fill, and after it every frame comes again. Its longest pass
//! and the ring's fewest free places are the figures of the case.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Burst, Bursted, BusyChannel, Counts, LastPass, PassTally, PassThreshold, Passes, PassesSet,
    PhySearches, Rate, Record, SetPasses, To, Window, Windowed,
};

use crate::first_frame::{fresh_sender, target};
use crate::ring_full::{burst_bound, went_on};
use crate::take_down::{fresh_receiver, traffic};
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// Each window, and the sender's frames meanwhile, back to back.
const WINDOW_MS: u32 = 2_000;
const FRAMES: u16 = 2_000;
const KEEPING_FRAMES: u16 = 5_000;
const LENGTH: u16 = 100;
/// The window that empties the ring before each.
const DRAIN_MS: u32 = 20;
/// The passes' period: about twenty in a window.
const PERIOD_MS: u32 = 100;
/// The fewest passes that make a window say something.
const LEAST_PASSES: u32 = 10;

/// The most frames of a quiet window that the air may leave without an acknowledgement.
///
/// SOURCE: HW_PAIR_FRAMES_LOST_TO_THE_AIR_20261225: about one frame in ten windows. At that rate
/// three fall into one window of some thousands, and a pass that took the air would cost a frame
/// each of [`LEAST_PASSES`] times.
const QUIET_LOST: u16 = 2;

/// What a window's passes are, and what they may cost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    /// The vendor's policy: one pass a second at most.
    Control,
    Light,
    Heavy,
    /// [`Self::Heavy`] that keeps the receiver's gain where the channel is busy: the sender's frames fill a part
    /// of the window alone, so some passes keep it and some calibrate.
    Keeping,
}

impl Kind {
    /// The sender's frames. A window that keeps the gain has them for most of its length, so that enough of its
    /// passes hear one.
    const fn frames(self) -> u16 {
        match self {
            Self::Control | Self::Light | Self::Heavy => FRAMES,
            Self::Keeping => KEEPING_FRAMES,
        }
    }

    const fn passes(self) -> Passes {
        match self {
            Self::Control => Passes::Vendor,
            Self::Light => Passes::Every {
                millis: PERIOD_MS,
                threshold: PassThreshold::Vendor,
                busy: BusyChannel::GoOn,
            },
            Self::Heavy => Passes::Every {
                millis: PERIOD_MS,
                threshold: PassThreshold::Zero,
                busy: BusyChannel::GoOn,
            },
            Self::Keeping => Passes::Every {
                millis: PERIOD_MS,
                threshold: PassThreshold::Zero,
                busy: BusyChannel::Keep,
            },
        }
    }
}

/// A window's verdict: the reason it fails.
fn judged(kind: Kind, windowed: &Windowed, sent: &Bursted, tally: PassTally) -> Result<(), String> {
    let (
        Windowed::Counted {
            counts,
            least_free,
            spares,
            rounds,
            ..
        },
        Bursted::Sent {
            ended,
            acknowledged,
            ..
        },
    ) = (windowed, sent)
    else {
        return Err(format!("{windowed:?}, {sent:?}"));
    };
    // The case's own order, before anything is said of the receiver.
    if counts.patterns != 0 && rounds.waiting >= u32::from(*spares) {
        return Err(format!("the window opened behind the burst: {rounds:?}"));
    }
    // An acknowledged frame is given, and none is given that was not sent. One whose
    // acknowledgement the air or a pass took is given and not acknowledged.
    if counts.patterns > u32::from(*ended) {
        return Err(format!("{} frames given of {ended} sent", counts.patterns));
    }
    let given = counts.patterns.min(u32::from(*acknowledged));
    went_on(
        &Counts {
            patterns: given,
            ..*counts
        },
        *acknowledged,
    )?;
    if *least_free == 0 {
        return Err("the ring was full at a service's start".to_owned());
    }
    if tally.conversions.not_ready != 0 {
        return Err(format!("conversions not ready: {tally:?}"));
    }
    if kind != Kind::Control && tally.passes < LEAST_PASSES {
        return Err(format!("{} passes in the window", tally.passes));
    }
    match kind {
        Kind::Heavy | Kind::Keeping if tally.recalibrated != tally.passes => {
            Err(format!("passes that recalibrated nothing: {tally:?}"))
        }
        // A pass that recalibrates converts: a window that says of none was not told.
        Kind::Heavy | Kind::Keeping if tally.conversions.ready == 0 => {
            Err(format!("no conversion was counted: {tally:?}"))
        }
        Kind::Keeping if tally.kept == 0 || tally.kept == tally.passes => Err(format!(
            "{} of {} passes kept the gain",
            tally.kept, tally.passes
        )),
        Kind::Heavy | Kind::Control | Kind::Light if tally.kept != 0 => Err(format!(
            "a pass that was not told to kept the gain: {tally:?}"
        )),
        Kind::Heavy | Kind::Keeping => Ok(()),
        Kind::Control | Kind::Light if ended.saturating_sub(*acknowledged) > QUIET_LOST => {
            Err(format!("{acknowledged} of {ended} frames acknowledged"))
        }
        Kind::Control | Kind::Light => Ok(()),
    }
}

/// Set the receiver's passes, and what the passes before did.
fn set(cx: &mut Cx<'_>, passes: Passes) -> Result<PassTally, Failure> {
    match cx.device(RECEIVER)?.call(SetPasses { passes }, STEP)? {
        PassesSet::Set(tally) => Ok(tally),
        other @ PassesSet::Refused(_) => Err(Failure::Fail(format!("receiver: {other:?}"))),
    }
}

pub(crate) fn tracked(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let (station, _registration) = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let mut failed = Vec::new();
    for (kind, name) in [
        (Kind::Control, "tracked-control"),
        (Kind::Light, "tracked-light"),
        (Kind::Heavy, "tracked-heavy"),
        (Kind::Keeping, "tracked-keeping"),
    ] {
        // The ring emptied and its count begun anew: between two windows nobody
        // gives buffers back, and the ring fills with the air's.
        let drain = Window {
            millis: DRAIN_MS,
            record: Record::Counts,
        };
        cx.device(RECEIVER)?.call(drain, within(DRAIN_MS))?;
        set(cx, kind.passes())?;
        // The window first: nobody gives buffers back before it, and a burst
        // ahead of it by thirty frames finds none left.
        let opened = cx.device(RECEIVER)?.post(Window {
            millis: WINDOW_MS,
            record: Record::Counts,
        })?;
        let sent: Bursted = cx.device(SENDER)?.call(
            Burst {
                to: To::Receiver { length: LENGTH },
                frames: kind.frames(),
                gap_micros: 0,
                rate: Rate::Ofdm6M,
            },
            burst_bound(kind.frames()),
        )?;
        let windowed: Windowed = cx.device(RECEIVER)?.wait(opened, within(WINDOW_MS))?;
        let tally = set(cx, Passes::Vendor)?;
        // Its temperature and what each child of it did.
        let last = cx.device(RECEIVER)?.call(LastPass, STEP)?;
        // The searches that ended at their limit since the registration, those of this window's
        // passes among them.
        let searches = cx.device(RECEIVER)?.call(PhySearches, STEP)?;
        keep(
            cx,
            RECEIVER,
            name,
            &serde_json::json!({ "window": windowed, "sent": sent, "passes": tally, "last": last, "searches": searches }),
        );
        if let Err(reason) = judged(kind, &windowed, &sent, tally) {
            failed.push(format!("{name}: {reason}"));
        }
        if let Err(reason) = traffic(cx)? {
            failed.push(format!("{name}: after it: {reason}"));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_radio_pair::{Conversions, Rounds, Signal, StreamUnits};

    fn window(patterns: u32, least_free: u8) -> Windowed {
        Windowed::Counted {
            counts: Counts {
                patterns,
                ..Counts::default()
            },
            signal: Signal::NoFrame,
            spares: 16,
            least_free,
            rounds: Rounds::default(),
            chains: core::iter::empty().collect(),
            stream: StreamUnits::default(),
            foreign: core::iter::empty().collect(),
        }
    }

    fn sent(ended: u16, acknowledged: u16) -> Bursted {
        Bursted::Sent {
            ended,
            acknowledged,
            reclaimed: 0,
            unheard: core::iter::empty().collect(),
        }
    }

    fn passes(passes: u32, recalibrated: u32) -> PassTally {
        PassTally {
            passes,
            recalibrated,
            conversions: Conversions {
                ready: 36 * recalibrated,
                ..Conversions::default()
            },
            ..PassTally::default()
        }
    }

    #[test]
    fn a_heavy_window_without_a_conversion_or_with_one_not_ready_fails() {
        let judged = |conversions| {
            let tally = PassTally {
                conversions,
                ..passes(20, 20)
            };
            judged(Kind::Heavy, &window(100, 9), &sent(100, 100), tally)
        };
        let none = judged(Conversions::default());
        assert!(none.is_err_and(|reason| reason.starts_with("no conversion was counted")));
        let late = judged(Conversions {
            ready: 719,
            not_ready: 1,
            ..Conversions::default()
        });
        assert!(late.is_err_and(|reason| reason.starts_with("conversions not ready")));
    }

    /// The passes of a window that keeps the gain: some kept, some calibrated.
    fn keeping(kept: u32) -> PassTally {
        PassTally {
            kept,
            ..passes(20, 20)
        }
    }

    #[test]
    fn a_window_that_keeps_the_gain_has_passes_of_both_kinds_and_no_other_has_one() {
        let judged = |kind, tally| judged(kind, &window(100, 9), &sent(100, 100), tally);
        assert_eq!(judged(Kind::Keeping, keeping(7)), Ok(()));
        for kept in [0, 20] {
            assert!(judged(Kind::Keeping, keeping(kept)).is_err(), "{kept}");
        }
        assert!(judged(Kind::Heavy, keeping(1)).is_err());
        assert!(
            judged(
                Kind::Light,
                PassTally {
                    kept: 1,
                    ..passes(20, 0)
                }
            )
            .is_err()
        );
    }

    /// The kinds with the passes that each of them makes.
    const KINDS: [(Kind, u32, u32); 3] = [
        (Kind::Control, 2, 0),
        (Kind::Light, 20, 0),
        (Kind::Heavy, 20, 20),
    ];

    /// The air may take `QUIET_LOST` acknowledgements of a quiet window, and a pass that
    /// recalibrates any number.
    #[test]
    fn a_quiet_window_loses_no_more_than_the_air_takes() {
        for (kind, made, recalibrated) in KINDS {
            for lost in 0..=QUIET_LOST + 1 {
                let acknowledged = 100 - lost;
                let holds = kind == Kind::Heavy || lost <= QUIET_LOST;
                assert_eq!(
                    judged(
                        kind,
                        &window(u32::from(acknowledged), 9),
                        &sent(100, acknowledged),
                        passes(made, recalibrated)
                    )
                    .is_ok(),
                    holds,
                    "{kind:?}: {lost}"
                );
            }
        }
    }

    /// In every window: a frame whose acknowledgement was lost is given all the same, an
    /// acknowledged one is never missing, and none is given that was not sent.
    #[test]
    fn what_is_given_lies_between_the_acknowledged_and_the_sent() {
        for (kind, made, recalibrated) in KINDS {
            for (given, holds) in [
                (97, false),
                (98, true),
                (99, true),
                (100, true),
                (101, false),
            ] {
                let judged = judged(
                    kind,
                    &window(given, 9),
                    &sent(100, 98),
                    passes(made, recalibrated),
                );
                assert_eq!(judged.is_ok(), holds, "{kind:?}: {given}");
            }
        }
    }

    #[test]
    fn a_window_behind_its_burst_is_named() {
        let mut late = window(90, 2);
        if let Windowed::Counted { rounds, .. } = &mut late {
            rounds.waiting = 16;
        }
        let judged = judged(Kind::Light, &late, &sent(100, 90), passes(20, 0));
        assert!(judged.is_err_and(|reason| reason.starts_with("the window opened behind")));
    }

    #[test]
    fn an_acknowledged_frame_lost_a_full_ring_and_too_few_passes_fail() {
        let heavy = |window, tally| judged(Kind::Heavy, &window, &sent(100, 100), tally);
        assert!(heavy(window(99, 9), passes(20, 20)).is_err());
        assert!(heavy(window(100, 0), passes(20, 20)).is_err());
        assert!(heavy(window(100, 9), passes(9, 9)).is_err());
        assert!(heavy(window(100, 9), passes(20, 19)).is_err());
    }
}
