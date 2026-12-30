//! `first-frame`: one frame of `L` octets from
//! the sender to a fresh boot of the receiver, its ring quiet. The ring's
//! first descriptor is the walker's BASE (`HW_RX_BASE_HEAD_20261122`): the
//! frame is the ring's first unit, a single in d0 or a chain from d0, and
//! the first service, the receive keeper's, gives it whole. The case is the
//! regression case of a defect in which a first frame of 193 to
//! 252 octets left a unit whose last buffer ended inside a header's length.
//!
//! The keeper serves the frame when it arrives, so its descriptors are
//! armed again before the case can read them: the case reads what the
//! walker and the keeper say. After the frame the walker's LAST is the
//! terminal's index and every seat is armed; the window holds one unit of
//! the sender's pattern with its `written` bytes; at the stop the keeper's
//! record has exactly one unit sent down (a single for a frame in d0, a
//! chain otherwise), no anomaly. The terminal's raw `LENGTH` is no longer
//! observed: the order computes the unit's length from it, so a wrong one
//! shows in `written`.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, Counters, Expect, Expecting, ReceiveCounters, Record,
    Seat, SentOne, Single, Stop, Target, Targeted, Window, Windowed,
};

use crate::{BRING_UP, RECEIVER, SENDER, STEP, keep, within};

/// The lengths: the edges of R's buffer, of the word rounding and of d0's.
/// d0 alone, a chain whose terminal ends inside a header's length, at its end, and of
/// three descriptors.
pub(crate) const LENGTHS: [u16; 4] = [100, 252, 253, 700];
/// Complete boots a length, and the boots a length may take in all.
const BOOTS: usize = 3;
const ATTEMPTS: usize = BOOTS + 5;
/// The window after the frame.
const WINDOW_MS: u32 = 1_000;
/// A unit's first buffer: 256 octets, the 64-octet header before the frame,
/// so 192 octets of frame; every later buffer of a chain 256.
const FIRST: u16 = 192;
const BUFFER: u16 = 256;
const HEADER: u16 = 64;

/// `value` over `unit`, rounded up; `unit` is never zero here.
const fn units(value: u16, unit: u16) -> u16 {
    match value.checked_div(unit) {
        Some(whole) if value.is_multiple_of(unit) => whole,
        Some(whole) => whole.saturating_add(1),
        None => 0,
    }
}

/// `value` rounded up to a word.
const fn word_rounded(value: u16) -> u16 {
    units(value, 4).saturating_mul(4)
}

/// Every descriptor armed: nothing heard, or all served again.
fn quiet(seats: &[Seat]) -> bool {
    !seats.is_empty() && seats.iter().all(|seat| *seat == Seat::Armed)
}

/// The units the keeper sent down over its run, by its record.
fn units_down(keeper: &service::KeeperRecord) -> u32 {
    keeper.rebound.saturating_add(keeper.joined)
}

/// What a frame of `length` leaves from d0 on: its terminal descriptor and
/// its `LENGTH` (a chain's first ones are continuations), and the bytes its
/// unit holds after the header. The case reads the terminal's index; the
/// `LENGTH` is the order's to turn into `written`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Expected {
    pub(crate) terminal: (usize, u16),
    pub(crate) written: u32,
}

pub(crate) fn expected(length: u16) -> Expected {
    let terminal = if length <= FIRST {
        (0, HEADER.saturating_add(word_rounded(length)))
    } else {
        let past = length.saturating_sub(FIRST);
        let more = units(past, BUFFER);
        let last = past.saturating_sub(BUFFER.saturating_mul(more.saturating_sub(1)));
        (usize::from(more), word_rounded(last))
    };
    Expected {
        terminal,
        written: u32::from(word_rounded(length)),
    }
}

/// Whether a boot is the fixed ring's: the walker's LAST at the frame's
/// terminal and every seat armed again, no indication, the window's one
/// unit of the sender's pattern of its length, and the keeper's one unit
/// down of the frame's kind with no anomaly.
fn fixed(
    ring: &service::RingState,
    counts: &service::Counts,
    keeper: &service::KeeperRecord,
    length: u16,
) -> Result<(), String> {
    let expected = expected(length);
    let terminal = u8::try_from(expected.terminal.0).map(service::PointsAt::Ring);
    if Ok(ring.standing.last) != terminal {
        return Err(format!(
            "{length}: the walker's last {:?}, not {terminal:?}",
            ring.standing.last
        ));
    }
    if !quiet(&ring.seats) {
        return Err(format!("{length}: seats not armed again: {:?}", ring.seats));
    }
    if let Some(anomaly) = &keeper.anomaly {
        return Err(format!("{length}: the keeper's anomaly {anomaly:?}"));
    }
    let kind = if expected.terminal.0 == 0 {
        (1, 0)
    } else {
        (0, 1)
    };
    if (keeper.rebound, keeper.joined) != kind {
        return Err(format!(
            "{length}: the keeper sent {} singles and {} chains, not {} and {}",
            keeper.rebound, keeper.joined, kind.0, kind.1
        ));
    }
    if counts.indications != 0 {
        return Err(format!("{length}: {} indications", counts.indications));
    }
    if (counts.patterns, counts.pattern_written) != (1, expected.written) {
        return Err(format!(
            "{length}: {} of the sender's units, the last of {} bytes, not one of {}",
            counts.patterns, counts.pattern_written, expected.written
        ));
    }
    Ok(())
}

/// How one boot ended.
enum Boot {
    /// The keeper sent exactly one unit down, the sender's end known: its
    /// record and whether it is the fixed ring's.
    Complete(serde_json::Value, Result<(), String>),
    /// Something else reached the ring, or the sender's end is unknown.
    Incomplete(String),
}

/// The ring's state in a counters answer.
pub(crate) fn ring(counted: &Counters) -> Result<&service::RingState, Failure> {
    match counted {
        Counters::Counted {
            ring: Some(ring), ..
        } => Ok(ring),
        other => Err(Failure::Fail(format!(
            "receiver: no ring's state: {other:?}"
        ))),
    }
}

/// The receiver on a fresh boot, brought up and told its sender; its
/// station's address.
pub(crate) fn fresh_receiver(cx: &mut Cx<'_>, sender: [u8; 6]) -> Result<[u8; 6], Failure> {
    let receiver = cx.device(RECEIVER)?;
    receiver.reset()?;
    let station = match receiver.call(BringUp, BRING_UP)? {
        BroughtUp::Up {
            station,
            phy: Some(phy),
            ..
        } => {
            crate::phy_clean(phy.record)
                .map_err(|record| Failure::Fail(format!("receiver: bring-up: {record}")))?;
            station
        }
        other => return Err(Failure::Fail(format!("receiver: bring-up: {other:?}"))),
    };
    match receiver.call(Expect { sender }, STEP)? {
        Expecting::Expecting => Ok(station),
        other @ Expecting::Refused(_) => Err(Failure::Fail(format!("receiver: expect: {other:?}"))),
    }
}

/// The sender on a fresh boot, brought up and told its receiver; its
/// station's address.
pub(crate) fn fresh_sender(cx: &mut Cx<'_>, receiver: Option<[u8; 6]>) -> Result<[u8; 6], Failure> {
    let device = cx.device(SENDER)?;
    device.reset()?;
    let station = match device.call(BringUp, BRING_UP)? {
        // Its PHY is the session's own: it has no reading of it.
        BroughtUp::Up { station, .. } => station,
        other => return Err(Failure::Fail(format!("sender: bring-up: {other:?}"))),
    };
    if let Some(receiver) = receiver {
        target(cx, receiver)?;
    }
    Ok(station)
}

pub(crate) fn target(cx: &mut Cx<'_>, receiver: [u8; 6]) -> Result<(), Failure> {
    match cx.device(SENDER)?.call(Target { receiver }, STEP)? {
        Targeted::Targeted => Ok(()),
        other @ Targeted::Refused(_) => Err(Failure::Fail(format!("sender: target: {other:?}"))),
    }
}

/// One boot of the receiver with one frame of `length`.
fn boot(cx: &mut Cx<'_>, length: u16, sender: [u8; 6]) -> Result<Boot, Failure> {
    fresh_receiver(cx, sender)?;
    let before = cx.device(RECEIVER)?.call(ReceiveCounters, STEP)?;
    if !quiet(&ring(&before)?.seats) {
        stop_receiver(cx)?;
        return Ok(Boot::Incomplete(
            "a frame reached the ring before the sender's".to_owned(),
        ));
    }
    let ended = cx.device(SENDER)?.call(Single { length }, STEP)?;
    let after = cx.device(RECEIVER)?.call(ReceiveCounters, STEP)?;
    let windowed = cx.device(RECEIVER)?.call(
        Window {
            millis: WINDOW_MS,
            record: Record::Counts,
        },
        within(WINDOW_MS),
    )?;
    let keeper = match cx.device(RECEIVER)?.call(Stop, STEP)? {
        service::Stopped::Stopped {
            keeper: Some(keeper),
            ..
        } => keeper,
        other => return Err(Failure::Fail(format!("receiver: stop: {other:?}"))),
    };
    let end = match ended {
        SentOne::Ended { end } => end,
        other => return Ok(Boot::Incomplete(format!("sender: single: {other:?}"))),
    };
    if units_down(&keeper) != 1 {
        return Ok(Boot::Incomplete(more_than_one(
            length, &keeper, end, &windowed,
        )));
    }
    let after_ring = ring(&after)?;
    let Windowed::Counted { counts, .. } = &windowed else {
        return Err(Failure::Fail(format!("receiver: window: {windowed:?}")));
    };
    let verdict = fixed(after_ring, counts, &keeper, length);
    Ok(Boot::Complete(
        serde_json::json!({
            "length": length,
            "end": format!("{end:?}"),
            "standing": after_ring.standing,
            "controls": after_ring.controls,
            "seats": after_ring.seats,
            "window": counts,
            "keeper": keeper,
            "expected": expected(length),
            "fixed": verdict.as_ref().err(),
        }),
        verdict,
    ))
}

/// Why a boot whose keeper sent other than one unit down is incomplete:
/// the keeper's record, the frame's end, and the window's units, its first
/// foreign ones by transmitter and length.
fn more_than_one(
    length: u16,
    keeper: &service::KeeperRecord,
    end: service::FrameEnd,
    windowed: &Windowed,
) -> String {
    let window = match windowed {
        Windowed::Counted {
            counts, foreign, ..
        } => {
            let named: Vec<String> = foreign
                .iter()
                .map(|unit| {
                    let transmitter = unit.transmitter.map_or_else(
                        || "none".to_owned(),
                        |address| {
                            address
                                .iter()
                                .map(|octet| format!("{octet:02x}"))
                                .collect::<Vec<_>>()
                                .join(":")
                        },
                    );
                    format!("{transmitter} {} {:?}", unit.length, unit.kind)
                })
                .collect();
            format!(
                "the sender's {}, foreign {}: [{}]",
                counts.patterns,
                counts.foreign,
                named.join(", ")
            )
        }
        other => format!("{other:?}"),
    };
    format!(
        "the keeper sent {} units down for one frame of {length}: {keeper:?}; the frame's end {end:?}; window: {window}",
        units_down(keeper)
    )
}

pub(crate) fn stop_receiver(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let stopped = cx.device(RECEIVER)?.call(Stop, STEP)?;
    let service::Stopped::Stopped {
        keeper: Some(keeper),
        ..
    } = stopped
    else {
        return Ok(());
    };
    if let Err(anomaly) = crate::kept(&keeper) {
        // The ring as the run left it: the words of the anomaly's moment.
        let ring = cx.device(RECEIVER)?.call(ReceiveCounters, STEP)?;
        crate::keep(cx, RECEIVER, "ring-at-the-stop", &ring);
        return Err(Failure::Fail(anomaly));
    }
    Ok(())
}

/// The case: every length, `BOOTS` complete boots each, a boot a foreign
/// frame or an unknown end took repeated up to `ATTEMPTS`; it fails when a
/// complete boot is not the fixed ring's.
pub(crate) fn first_frame(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let mut receiver = None;
    let mut short = Vec::new();
    let mut refuted = Vec::new();
    let mut table = Vec::new();
    for length in LENGTHS {
        let mut complete = 0;
        let mut incomplete = Vec::new();
        for _attempt in 0..ATTEMPTS {
            if complete == BOOTS {
                break;
            }
            if receiver.is_none() {
                let station = fresh_receiver(cx, sender)?;
                stop_receiver(cx)?;
                target(cx, station)?;
                receiver = Some(station);
            }
            match boot(cx, length, sender)? {
                Boot::Complete(record, verdict) => {
                    complete = complete.saturating_add(1);
                    table.push(record);
                    if let Err(reason) = verdict {
                        refuted.push(reason);
                    }
                }
                Boot::Incomplete(reason) => {
                    // A sender whose step failed refuses its next frame: a
                    // fresh boot of it, told its receiver again.
                    if reason.starts_with("sender:") {
                        fresh_sender(cx, receiver)?;
                    }
                    incomplete.push(reason);
                }
            }
        }
        keep(
            cx,
            RECEIVER,
            &format!("first-frame-{length}-incomplete"),
            &incomplete,
        );
        if complete < BOOTS {
            short.push(format!("{length}: {complete} of {BOOTS} boots"));
        }
    }
    keep(cx, RECEIVER, "first-frame", &table);
    if !refuted.is_empty() {
        return Err(Failure::Fail(refuted.join("; ")));
    }
    if short.is_empty() {
        Ok(())
    } else {
        Err(Failure::Incomplete(short.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_from_d0_ends_where_its_length_puts_it() {
        assert_eq!(expected(100).terminal, (0, 164));
        assert_eq!(expected(192).terminal, (0, 256));
        assert_eq!(expected(193).terminal, (1, 4));
        assert_eq!(expected(252).terminal, (1, 60));
        assert_eq!(expected(253).terminal, (1, 64));
        assert_eq!(expected(448).terminal, (1, 256));
        assert_eq!(expected(449).terminal, (2, 4));
        assert_eq!(expected(700).terminal, (2, 252));
        assert_eq!(expected(253).written, 256);
        assert_eq!(expected(700).written, 700);
    }

    fn ring_after(last: service::PointsAt) -> service::RingState {
        service::RingState {
            standing: service::Standing {
                last,
                ..service::Standing::default()
            },
            controls: Default::default(),
            seats: [Seat::Armed; 16].into_iter().collect(),
        }
    }

    fn sent(rebound: u32, joined: u32) -> service::KeeperRecord {
        service::KeeperRecord {
            rebound,
            joined,
            ..service::KeeperRecord::default()
        }
    }

    #[test]
    fn a_boot_is_complete_with_exactly_one_unit_down() {
        let mut seats = vec![Seat::Armed; 16];
        assert!(quiet(&seats));
        assert_eq!(units_down(&sent(0, 0)), 0, "nothing heard");
        assert_eq!(units_down(&sent(1, 0)), 1);
        assert_eq!(units_down(&sent(0, 1)), 1);
        assert_eq!(units_down(&sent(1, 1)), 2, "a second frame");
        seats[1] = Seat::Done { length: 108 };
        assert!(!quiet(&seats), "a seat not armed again");
    }

    #[test]
    fn an_incomplete_boot_names_its_foreign_units_and_the_frame_s_end() {
        let windowed = Windowed::Counted {
            counts: service::Counts {
                patterns: 1,
                foreign: 2,
                ..service::Counts::default()
            },
            signal: service::Signal::default(),
            least_free: 0,
            rounds: oer_hil_services_radio_pair::Rounds::default(),
            spares: 0,
            chains: Default::default(),
            stream: service::StreamUnits::default(),
            foreign: [
                service::ForeignUnit {
                    transmitter: Some([0x02, 0x00, 0x00, 0x00, 0x09, 0x29]),
                    length: 244,
                    kind: service::UnitKind::Joined,
                },
                service::ForeignUnit {
                    transmitter: None,
                    length: 14,
                    kind: service::UnitKind::Single,
                },
            ]
            .into_iter()
            .collect(),
        };
        let reason = more_than_one(252, &sent(1, 2), service::FrameEnd::Acknowledged, &windowed);
        assert!(reason.starts_with("the keeper sent 3 units down for one frame of 252"));
        assert!(reason.contains("the frame's end Acknowledged"), "{reason}");
        assert!(
            reason.contains(
                "the sender's 1, foreign 2: [02:00:00:00:09:29 244 Joined, none 14 Single]"
            ),
            "{reason}"
        );
    }

    #[test]
    fn a_boot_is_the_fixed_ring_s_only_with_the_one_unit_of_its_length() {
        let counts = service::Counts {
            chains: 1,
            patterns: 1,
            pattern_written: 252,
            ..service::Counts::default()
        };
        let ring = ring_after(service::PointsAt::Ring(1));
        assert_eq!(fixed(&ring, &counts, &sent(0, 1), 252), Ok(()));
        let standing = service::Counts {
            indications: 4_740,
            ..counts
        };
        assert!(
            fixed(&ring, &standing, &sent(0, 1), 252).is_err(),
            "a unit whose last buffer ends inside a header's length"
        );
        let foreign = service::Counts {
            patterns: 0,
            ..counts
        };
        assert!(
            fixed(&ring, &foreign, &sent(0, 1), 252).is_err(),
            "not the sender's frame"
        );
        let short = service::Counts {
            pattern_written: 192,
            ..counts
        };
        assert!(
            fixed(&ring, &short, &sent(0, 1), 252).is_err(),
            "a unit of the wrong length: the terminal's LENGTH read wrong"
        );
        assert!(
            fixed(
                &ring_after(service::PointsAt::Ring(0)),
                &counts,
                &sent(0, 1),
                252
            )
            .is_err(),
            "the old ring's d0"
        );
        assert!(
            fixed(&ring, &counts, &sent(1, 0), 252).is_err(),
            "a chain sent down as a single"
        );
        let mut seated = ring_after(service::PointsAt::Ring(1));
        seated.seats[1] = Seat::Done { length: 60 };
        assert!(
            fixed(&seated, &counts, &sent(0, 1), 252).is_err(),
            "a seat not armed again"
        );
        let anomalous = service::KeeperRecord {
            anomaly: Some(service::AnomalySeen::Length { word: 1 }),
            ..sent(0, 1)
        };
        assert!(
            fixed(&ring, &counts, &anomalous, 252).is_err(),
            "the keeper's anomaly"
        );
        let single = service::Counts {
            chains: 0,
            pattern_written: 100,
            ..counts
        };
        assert_eq!(
            fixed(
                &ring_after(service::PointsAt::Ring(0)),
                &single,
                &sent(1, 0),
                100
            ),
            Ok(()),
            "a frame in d0 is a single at d0"
        );
    }
}
