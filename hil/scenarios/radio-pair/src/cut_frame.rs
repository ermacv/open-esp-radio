//! `cut-frame` (`tasks/497`, `tasks/498`; this branch is not merged): a frame
//! longer than what is armed ahead of it, on the receiver's ring of six
//! descriptors (960 bytes above the floors). Four states, each three times
//! on a ring published anew. Before any write, and after each act, the
//! receiver reads its ring raw ([`service::Observation`]); the case decides
//! nothing by what it reads. Its tables are the record. Then the ring closed
//! by the probe (`tasks/500`, the owner's question): nine frames into a
//! ring whose last link names its first, nobody serving.

use oer_hil_services_radio_pair::{
    Act, Acted, Acting, Burst, Bursted, Look, Looked, SentOne, Single, To,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::ring_full::burst_bound;
use crate::{RECEIVER, SENDER, STEP, keep};

/// Each observation's repeats, and the attempts a foreign frame may take.
const REPEATS: usize = 3;
const ATTEMPTS: usize = 8;
/// The singles left unserved before the long frame, and their length.
const SINGLES: u16 = 3;
const SINGLE: u16 = 100;
/// The ordinary frames after the first act.
const ORDINARY: u16 = 3;

/// One state of `tasks/498`'s table.
#[derive(Clone, Copy, Debug, serde::Serialize)]
struct State {
    number: u8,
    /// Singles completed and not served before the long frame.
    singles: u16,
    /// The long frame: broadcast or addressed (acknowledged), its octets.
    broadcast: Frame,
    length: u16,
    /// The first act: one service, or the probe's way out.
    act: Acting,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
enum Frame {
    Broadcast,
    Addressed,
}

const STATES: [State; 4] = [
    State {
        number: 1,
        singles: 0,
        broadcast: Frame::Broadcast,
        length: 1_500,
        act: Acting::WayOut,
    },
    State {
        number: 2,
        singles: SINGLES,
        broadcast: Frame::Broadcast,
        length: 900,
        act: Acting::Serve,
    },
    State {
        number: 3,
        singles: SINGLES,
        broadcast: Frame::Addressed,
        length: 900,
        act: Acting::Serve,
    },
    State {
        number: 4,
        singles: 0,
        broadcast: Frame::Addressed,
        length: 1_500,
        act: Acting::WayOut,
    },
];

/// Whether a service gave a frame of another station than the sender (by
/// Address 2's last octet).
fn foreign(acted: &Acted, sender: [u8; 6]) -> bool {
    match acted {
        Acted::Served { given, .. } => given.iter().any(|each| each.from != sender[5]),
        Acted::WayOut { .. } | Acted::Closed { .. } | Acted::Rung { .. } | Acted::Refused(_) => {
            false
        }
    }
}

/// Whether the ring read before the sender's frames had a completed
/// descriptor: another station's frame.
fn not_quiet(looked: &Looked) -> bool {
    match looked {
        Looked::Looked(observation) => observation.completed != 0,
        Looked::Refused(_) => true,
    }
}

/// One observation of `state` into `record`, step by step, so that a step's
/// failure leaves what was read before it; whether another station's frame
/// fell into it.
fn observe(
    cx: &mut Cx<'_>,
    state: State,
    sender: [u8; 6],
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<bool, Failure> {
    let mut put = |key: &str, value: serde_json::Value| {
        record.insert(key.to_owned(), value);
    };
    put("state", serde_json::to_value(state).unwrap_or_default());
    fresh_receiver(cx, sender)?;
    let quiet: Looked = cx.device(RECEIVER)?.call(Look { floor_of: 0 }, STEP)?;
    let was_busy = not_quiet(&quiet);
    put("quiet", serde_json::to_value(&quiet).unwrap_or_default());
    let singles: Option<Bursted> = if state.singles == 0 {
        None
    } else {
        Some(cx.device(SENDER)?.call(
            Burst {
                to: To::Receiver { length: SINGLE },
                frames: state.singles,
                gap_micros: 0,
            },
            burst_bound(state.singles),
        )?)
    };
    put("singles", serde_json::to_value(singles).unwrap_or_default());
    let long = match state.broadcast {
        Frame::Broadcast => {
            let sent: Bursted = cx.device(SENDER)?.call(
                Burst {
                    to: To::ProbeRequest {
                        length: state.length,
                    },
                    frames: 1,
                    gap_micros: 0,
                },
                burst_bound(1),
            )?;
            serde_json::to_value(sent)
        }
        Frame::Addressed => {
            let sent: SentOne = cx.device(SENDER)?.call(
                Single {
                    length: state.length,
                },
                STEP,
            )?;
            serde_json::to_value(sent)
        }
    }
    .unwrap_or_default();
    put("long", long);
    let floor_of = u8::try_from(state.singles).unwrap_or(u8::MAX);
    let before: Looked = cx.device(RECEIVER)?.call(Look { floor_of }, STEP)?;
    put("before", serde_json::to_value(&before).unwrap_or_default());
    let first: Acted = cx.device(RECEIVER)?.call(
        Act {
            act: state.act,
            floor_of,
        },
        STEP,
    )?;
    put("first", serde_json::to_value(&first).unwrap_or_default());
    let ordinary: Bursted = cx.device(SENDER)?.call(
        Burst {
            to: To::Receiver { length: SINGLE },
            frames: ORDINARY,
            gap_micros: 0,
        },
        burst_bound(ORDINARY),
    )?;
    put(
        "ordinary",
        serde_json::to_value(ordinary).unwrap_or_default(),
    );
    let last: Acted = cx.device(RECEIVER)?.call(
        Act {
            act: Acting::Serve,
            floor_of: 0,
        },
        STEP,
    )?;
    put("last", serde_json::to_value(&last).unwrap_or_default());
    stop_receiver(cx)?;
    let foreign = was_busy || foreign(&first, sender) || foreign(&last, sender);
    put("foreign", serde_json::Value::Bool(foreign));
    Ok(foreign)
}

/// The frames of the closed ring (`tasks/500`): nine of 100 octets, each
/// sent and awaited alone, told apart by the sender's frame number.
const CLOSED_FRAMES: u16 = 9;

/// The closed ring's frames: addressed (5a) or broadcast (5b).
const CLOSED: [(&str, Frame); 2] = [("5a", Frame::Addressed), ("5b", Frame::Broadcast)];

/// One observation of the ring closed by the probe into `record`; whether
/// the ring was not quiet before the frames.
fn observe_closed(
    cx: &mut Cx<'_>,
    frame: Frame,
    sender: [u8; 6],
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<bool, Failure> {
    let mut put = |key: &str, value: serde_json::Value| {
        record.insert(key.to_owned(), value);
    };
    put("frames", serde_json::to_value(frame).unwrap_or_default());
    fresh_receiver(cx, sender)?;
    let quiet: Looked = cx.device(RECEIVER)?.call(Look { floor_of: 0 }, STEP)?;
    let was_busy = not_quiet(&quiet);
    put("quiet", serde_json::to_value(&quiet).unwrap_or_default());
    let closed: Acted = cx.device(RECEIVER)?.call(
        Act {
            act: Acting::Close,
            floor_of: 0,
        },
        STEP,
    )?;
    put("closed", serde_json::to_value(&closed).unwrap_or_default());
    let mut sent = Vec::new();
    for _ in 0..CLOSED_FRAMES {
        let one = match frame {
            Frame::Addressed => {
                let ended: SentOne = cx.device(SENDER)?.call(Single { length: SINGLE }, STEP)?;
                serde_json::to_value(ended)
            }
            Frame::Broadcast => {
                let ended: Bursted = cx.device(SENDER)?.call(
                    Burst {
                        to: To::ProbeRequest { length: SINGLE },
                        frames: 1,
                        gap_micros: 0,
                    },
                    burst_bound(1),
                )?;
                serde_json::to_value(ended)
            }
        };
        sent.push(one.unwrap_or_default());
        put("sent", serde_json::Value::Array(sent.clone()));
    }
    let mut looks = Vec::new();
    for floor_of in 0..6_u8 {
        let looked: Looked = cx.device(RECEIVER)?.call(Look { floor_of }, STEP)?;
        looks.push(serde_json::to_value(&looked).unwrap_or_default());
        put("looks", serde_json::Value::Array(looks.clone()));
    }
    stop_receiver(cx)?;
    put("foreign", serde_json::Value::Bool(was_busy));
    Ok(was_busy)
}

/// The controls (`tasks/501`): one frame into the ring of six armed whole.
/// The lengths in descriptors are `word_padded(64 + length) / 256`
/// (`HW_RX_CHAIN_LAPS_20261117`): 400 takes two, 1 150 five (it ends before
/// the tail), 1 350 six (it ends in the tail), each inside its count.
const CONTROLS: [(&str, Frame, u16); 6] = [
    ("c1", Frame::Broadcast, 400),
    ("c2", Frame::Addressed, 400),
    ("c3", Frame::Broadcast, 1_150),
    ("c4", Frame::Broadcast, 1_350),
    ("c5", Frame::Addressed, 1_150),
    ("c6", Frame::Addressed, 1_350),
];

/// One control into `record`: the frame, the sender's answer, then the ring
/// read six times, a buffer each; whether the ring was not quiet before it.
fn observe_control(
    cx: &mut Cx<'_>,
    frame: Frame,
    length: u16,
    sender: [u8; 6],
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<bool, Failure> {
    let mut put = |key: &str, value: serde_json::Value| {
        record.insert(key.to_owned(), value);
    };
    put("frame", serde_json::to_value(frame).unwrap_or_default());
    put("length", serde_json::Value::from(length));
    fresh_receiver(cx, sender)?;
    let quiet: Looked = cx.device(RECEIVER)?.call(Look { floor_of: 0 }, STEP)?;
    let was_busy = not_quiet(&quiet);
    put("quiet", serde_json::to_value(&quiet).unwrap_or_default());
    let sent = match frame {
        Frame::Addressed => {
            let ended: SentOne = cx.device(SENDER)?.call(Single { length }, STEP)?;
            serde_json::to_value(ended)
        }
        Frame::Broadcast => {
            let ended: Bursted = cx.device(SENDER)?.call(
                Burst {
                    to: To::ProbeRequest { length },
                    frames: 1,
                    gap_micros: 0,
                },
                burst_bound(1),
            )?;
            serde_json::to_value(ended)
        }
    };
    put("sent", sent.unwrap_or_default());
    let mut looks = Vec::new();
    for floor_of in 0..6_u8 {
        let looked: Looked = cx.device(RECEIVER)?.call(Look { floor_of }, STEP)?;
        looks.push(serde_json::to_value(&looked).unwrap_or_default());
        put("looks", serde_json::Value::Array(looks.clone()));
    }
    stop_receiver(cx)?;
    put("foreign", serde_json::Value::Bool(was_busy));
    Ok(was_busy)
}

/// `cut-control` (`tasks/501`): the six controls, three counted each.
pub(crate) fn cut_control(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    stop_receiver(cx)?;
    target(cx, station)?;
    let mut short = Vec::new();
    for (name, frame, length) in CONTROLS {
        let (mut complete, mut attempt) = (0, 0_u32);
        for _ in 0..ATTEMPTS {
            if complete == REPEATS {
                break;
            }
            let mut record = serde_json::Map::new();
            let observed = observe_control(cx, frame, length, sender, &mut record);
            attempt = attempt.saturating_add(1);
            keep(
                cx,
                RECEIVER,
                &format!("cut-control/{name}-{attempt}"),
                &record,
            );
            if !observed? {
                complete = complete.saturating_add(1);
            }
        }
        if complete < REPEATS {
            short.push(format!("{name}: {complete} of {REPEATS}"));
        }
    }
    if short.is_empty() {
        Ok(())
    } else {
        Err(Failure::Incomplete(short.join("; ")))
    }
}

/// The ways out of the tail written whole (`tasks/502`).
#[derive(Clone, Copy, Debug, serde::Serialize)]
enum Way {
    /// The state alone: three addressed frames after it.
    W0,
    /// The probe's way out, three frames, then the last descriptor rejoined
    /// and six frames.
    W1,
    /// The probe's republication with BASE, then nine frames in three groups.
    W2,
}

/// The long broadcast that ends in the tail of the ring of six.
const TAIL_WRITTEN: u16 = 1_350;

/// The ring read six times, a buffer each, under `key` in `record`.
fn looks(
    cx: &mut Cx<'_>,
    key: &str,
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), Failure> {
    let mut read = Vec::new();
    for floor_of in 0..6_u8 {
        let looked: Looked = cx.device(RECEIVER)?.call(Look { floor_of }, STEP)?;
        read.push(serde_json::to_value(&looked).unwrap_or_default());
        record.insert(key.to_owned(), serde_json::Value::Array(read.clone()));
    }
    Ok(())
}

/// `frames` addressed singles of 100 octets, each awaited alone, under `key`.
fn singles(
    cx: &mut Cx<'_>,
    frames: u16,
    key: &str,
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), Failure> {
    let mut sent = Vec::new();
    for _ in 0..frames {
        let ended: SentOne = cx.device(SENDER)?.call(Single { length: SINGLE }, STEP)?;
        sent.push(serde_json::to_value(ended).unwrap_or_default());
        record.insert(key.to_owned(), serde_json::Value::Array(sent.clone()));
    }
    Ok(())
}

/// One act of the probe under `key`.
fn act(
    cx: &mut Cx<'_>,
    act: Acting,
    key: &str,
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), Failure> {
    let acted: Acted = cx.device(RECEIVER)?.call(Act { act, floor_of: 0 }, STEP)?;
    record.insert(
        key.to_owned(),
        serde_json::to_value(&acted).unwrap_or_default(),
    );
    Ok(())
}

/// One observation of `way` into `record`; whether the ring was not quiet
/// before the long frame.
fn observe_way(
    cx: &mut Cx<'_>,
    way: Way,
    sender: [u8; 6],
    record: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<bool, Failure> {
    record.insert(
        "way".to_owned(),
        serde_json::to_value(way).unwrap_or_default(),
    );
    fresh_receiver(cx, sender)?;
    let quiet: Looked = cx.device(RECEIVER)?.call(Look { floor_of: 0 }, STEP)?;
    let was_busy = not_quiet(&quiet);
    record.insert(
        "quiet".to_owned(),
        serde_json::to_value(&quiet).unwrap_or_default(),
    );
    let long: Bursted = cx.device(SENDER)?.call(
        Burst {
            to: To::ProbeRequest {
                length: TAIL_WRITTEN,
            },
            frames: 1,
            gap_micros: 0,
        },
        burst_bound(1),
    )?;
    record.insert(
        "long".to_owned(),
        serde_json::to_value(long).unwrap_or_default(),
    );
    looks(cx, "after-long", record)?;
    match way {
        Way::W0 => {
            singles(cx, 3, "sent", record)?;
            looks(cx, "after-sent", record)?;
        }
        Way::W1 => {
            act(cx, Acting::WayOut, "way-out", record)?;
            singles(cx, 3, "sent", record)?;
            looks(cx, "after-sent", record)?;
            act(cx, Acting::RejoinLast, "rejoin", record)?;
            singles(cx, 6, "sent-again", record)?;
            looks(cx, "after-sent-again", record)?;
        }
        Way::W2 => {
            act(cx, Acting::Republish, "republish", record)?;
            for group in 1..=3 {
                singles(cx, 3, &format!("sent-{group}"), record)?;
                looks(cx, &format!("after-sent-{group}"), record)?;
            }
        }
    }
    stop_receiver(cx)?;
    record.insert("foreign".to_owned(), serde_json::Value::Bool(was_busy));
    Ok(was_busy)
}

/// `cut-way` (`tasks/502`): the three ways, three counted each.
pub(crate) fn cut_way(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    stop_receiver(cx)?;
    target(cx, station)?;
    let mut short = Vec::new();
    for (name, way) in [("w0", Way::W0), ("w1", Way::W1), ("w2", Way::W2)] {
        let (mut complete, mut attempt) = (0, 0_u32);
        for _ in 0..ATTEMPTS {
            if complete == REPEATS {
                break;
            }
            let mut record = serde_json::Map::new();
            let observed = observe_way(cx, way, sender, &mut record);
            attempt = attempt.saturating_add(1);
            keep(cx, RECEIVER, &format!("cut-way/{name}-{attempt}"), &record);
            if !observed? {
                complete = complete.saturating_add(1);
            }
        }
        if complete < REPEATS {
            short.push(format!("{name}: {complete} of {REPEATS}"));
        }
    }
    if short.is_empty() {
        Ok(())
    } else {
        Err(Failure::Incomplete(short.join("; ")))
    }
}

pub(crate) fn cut_frame(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    stop_receiver(cx)?;
    target(cx, station)?;
    let mut short = Vec::new();
    for state in STATES {
        let (mut complete, mut attempt) = (0, 0_u32);
        for _ in 0..ATTEMPTS {
            if complete == REPEATS {
                break;
            }
            let mut record = serde_json::Map::new();
            let observed = observe(cx, state, sender, &mut record);
            attempt = attempt.saturating_add(1);
            // Kept as soon as it is made, whatever it ended in.
            keep(
                cx,
                RECEIVER,
                &format!("cut-frame/{}-{attempt}", state.number),
                &record,
            );
            if !observed? {
                complete = complete.saturating_add(1);
            }
        }
        if complete < REPEATS {
            short.push(format!("state {}: {complete} of {REPEATS}", state.number));
        }
    }
    for (name, frame) in CLOSED {
        let (mut complete, mut attempt) = (0, 0_u32);
        for _ in 0..ATTEMPTS {
            if complete == REPEATS {
                break;
            }
            let mut record = serde_json::Map::new();
            let observed = observe_closed(cx, frame, sender, &mut record);
            attempt = attempt.saturating_add(1);
            keep(
                cx,
                RECEIVER,
                &format!("cut-frame/{name}-{attempt}"),
                &record,
            );
            if !observed? {
                complete = complete.saturating_add(1);
            }
        }
        if complete < REPEATS {
            short.push(format!("state {name}: {complete} of {REPEATS}"));
        }
    }
    if !short.is_empty() {
        return Err(Failure::Incomplete(short.join("; ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_radio_pair as service;

    fn given(from: u8) -> service::Given {
        service::Given {
            how: service::GivenAs::Rebound,
            len: 100,
            check: service::Checked::SenderWhole,
            kind: 0x08,
            from,
        }
    }

    fn observation(completed: u8) -> service::Observation {
        service::Observation {
            last: 0,
            next: 0,
            reload_pending: false,
            start: 0,
            tail: 5,
            words: Default::default(),
            completed,
            links: Default::default(),
            floor_of: 0,
            floor: Default::default(),
        }
    }

    fn served(from: &[u8]) -> Acted {
        let observation = observation(0);
        Acted::Served {
            given: from.iter().map(|&each| given(each)).collect(),
            rebound: 0,
            joined: 0,
            longer: 0,
            stop: 0,
            ended: 0,
            after: observation,
        }
    }

    #[test]
    fn a_frame_of_another_station_marks_the_observation_for_a_repeat() {
        let sender = [2, 0, 0, 0, 0, 7];
        assert!(!foreign(&served(&[7, 7]), sender));
        assert!(foreign(&served(&[7, 9]), sender));
        assert!(!foreign(&Acted::Refused(service::Refusal::Down), sender));
    }

    #[test]
    fn the_long_broadcast_of_the_ways_ends_in_the_tail() {
        let bytes = (64 + usize::from(TAIL_WRITTEN)).div_ceil(4) * 4;
        assert_eq!(bytes.div_ceil(256), 6);
        assert_ne!(bytes % 256, 0);
    }

    #[test]
    fn the_controls_end_before_the_tail_or_in_it() {
        // Descriptors of 256 bytes, the 64-byte header below the floor.
        let descriptors = |length: u16| ((64 + usize::from(length)).div_ceil(4) * 4).div_ceil(256);
        let lengths: Vec<_> = CONTROLS
            .iter()
            .map(|(_, _, length)| descriptors(*length))
            .collect();
        assert_eq!(lengths, [2, 2, 5, 6, 5, 6]);
        // Each inside its count, not on its edge: 1 214 and 1 414 bytes.
        let bytes: Vec<_> = CONTROLS
            .iter()
            .map(|(_, _, length)| 64 + usize::from(*length))
            .collect();
        assert!(bytes.iter().all(|bytes| bytes % 256 != 0));
    }

    #[test]
    fn the_four_states_are_the_task_s_table() {
        let lengths: Vec<_> = STATES
            .iter()
            .map(|state| (state.singles, state.length))
            .collect();
        assert_eq!(lengths, [(0, 1_500), (3, 900), (3, 900), (0, 1_500)]);
    }

    #[test]
    fn a_completed_word_before_the_sender_s_frames_is_another_station_s() {
        assert!(!not_quiet(&Looked::Looked(observation(0))));
        assert!(not_quiet(&Looked::Looked(observation(1))));
        assert!(not_quiet(&Looked::Refused(service::Refusal::Down)));
    }
}
