//! The MAC's transmit queues 4 to 7: whether an engine with
//! its own contention stands behind each.
//!
//! `queues`: a hundred frames on each queue alone, then against queue
//! 0, the two released from one moment with the shorter wait first on the
//! one side and then on the other.
//!
//! What queues 4 to 7 do is kept, never judged: the question is the
//! hardware's. The verdict is the method's own. Queues 0 and 1, whose
//! engines are known, go first the same way; where their order is not the
//! one their contention gives, the runs of the others say nothing.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Lane, Marked, Marks, Order, PAGE_MARKS, QUEUE_REPEATS, QueueRan, QueueRun,
    Record, WINDOW_MARKS, Window, Windowed,
};
use serde::Serialize;

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver};
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// The queues asked about.
const HIGH: [u8; 4] = [4, 5, 6, 7];
/// The queues whose engines are known: the control.
const KNOWN: [u8; 2] = [0, 1];
/// The window: every repeat silent takes its bound of 25 ms and a frame of
/// queue 0 after it, under this.
const WINDOW_MS: u32 = 3_500;
/// The window's head start: a request reaches the receiver's radio task some
/// tens of milliseconds after the host sends it, and a run's frames take
/// that long too.
const HEAD_START: std::time::Duration = std::time::Duration::from_millis(200);

/// The pages of a window's marks.
const PAGES: u8 = {
    if WINDOW_MARKS != 4 * PAGE_MARKS {
        panic!("a window's marks fill four pages");
    }
    4
};

/// The vendor's contention of its transmit context 4: AIFSN 1, no backoff
/// (`BLOB_LIBPP_TX_CONTEXT_4_20261109`).
const fn soon(queue: u8) -> Lane {
    Lane {
        queue,
        aifsn: 1,
        backoff: 0,
    }
}
/// The voice category's AIFSN and its CWmin's most slots.
const fn voice(queue: u8) -> Lane {
    Lane {
        queue,
        aifsn: 2,
        backoff: 3,
    }
}
/// The background category's.
const fn late(queue: u8) -> Lane {
    Lane {
        backoff: 15,
        ..late_by_aifsn(queue)
    }
}
/// A wait longer than [`voice`]'s by its AIFSN alone.
const fn late_by_aifsn(queue: u8) -> Lane {
    Lane {
        queue,
        aifsn: 7,
        backoff: 0,
    }
}
/// A wait longer than [`voice`]'s by its slots alone.
const fn late_by_slots(queue: u8) -> Lane {
    Lane {
        queue,
        aifsn: 1,
        backoff: 15,
    }
}

/// What the receiver heard of one run, repeat by repeat.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
struct Heard {
    /// The repeats of which the lane's frame came, and the other's.
    lane: usize,
    against: usize,
    /// Of the repeats of which both came, whose came first.
    lane_first: usize,
    against_first: usize,
    /// Marks of no frame of the run, or of a frame that came before.
    other: usize,
}

/// What `marks`, in the air's order, say of `run`.
fn heard(run: &QueueRun, marks: &[u16]) -> Heard {
    let at = |queue: u8, repeat: u8| {
        let mark = service::mark(queue, repeat);
        marks.iter().position(|seen| *seen == mark)
    };
    let both: Vec<(Option<usize>, Option<usize>)> = (0..run.repeats)
        .map(|repeat| {
            (
                at(run.lane.queue, repeat),
                run.against.and_then(|against| at(against.queue, repeat)),
            )
        })
        .collect();
    let count = |kind: fn(&(Option<usize>, Option<usize>)) -> bool| {
        both.iter().filter(|places| kind(places)).count()
    };
    let lane = count(|(lane, _)| lane.is_some());
    let against = count(|(_, against)| against.is_some());
    Heard {
        lane,
        against,
        lane_first: count(|places| matches!(places, (Some(lane), Some(against)) if lane < against)),
        against_first: count(
            |places| matches!(places, (Some(lane), Some(against)) if lane > against),
        ),
        other: marks.len().saturating_sub(lane).saturating_sub(against),
    }
}

/// One run with everything it left.
#[derive(Debug, Serialize)]
struct Ran {
    run: QueueRun,
    sent: QueueRan,
    heard: Heard,
    /// The marks as they came, for a second reading.
    marks: Vec<u16>,
    window: service::Counts,
}

/// `run` on the sender under the receiver's window.
fn run(cx: &mut Cx<'_>, run: QueueRun) -> Result<Ran, Failure> {
    let posted = cx.device(RECEIVER)?.post(Window {
        millis: WINDOW_MS,
        record: Record::Counts,
    })?;
    std::thread::sleep(HEAD_START);
    let sent: QueueRan = cx.device(SENDER)?.call(run, within(WINDOW_MS))?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, within(WINDOW_MS))?;
    let Windowed::Counted { counts, .. } = windowed else {
        return Err(Failure::Fail(format!("receiver: window: {windowed:?}")));
    };
    let mut marks = Vec::new();
    for page in 0..PAGES {
        match cx.device(RECEIVER)?.call(Marks { page }, STEP)? {
            Marked::Page { marks: these, .. } => marks.extend(these),
            Marked::Refused(refusal) => {
                return Err(Failure::Fail(format!("receiver: marks: {refusal:?}")));
            }
        }
    }
    Ok(Ran {
        run,
        sent,
        heard: heard(&run, &marks),
        marks,
        window: counts,
    })
}

/// Why a control run does not show the method works: `run` on queues whose
/// engines are known, `first` the lane whose contention is shorter.
fn control(ran: &Ran, first: First) -> Result<(), String> {
    let QueueRan::Ran {
        lane,
        against,
        published_first,
        published_second,
        hung: None,
    } = ran.sent
    else {
        return Err(format!("control {:?}: {:?}", ran.run, ran.sent));
    };
    let all = u16::from(ran.run.repeats);
    if lane.completed != all || against.is_some_and(|against| against.completed != all) {
        return Err(format!(
            "control {:?}: not all sent: {lane:?}, {against:?}",
            ran.run
        ));
    }
    if ran.heard.lane == 0 {
        return Err(format!("control {:?}: nothing heard", ran.run));
    }
    let won = |order: Order| match first {
        First::Alone => 0,
        First::Lane => order.lane,
        First::Against => order.against,
    };
    let wrong = match first {
        First::Alone => 0,
        First::Lane => ran.heard.against_first,
        First::Against => ran.heard.lane_first,
    };
    let told = u32::from(won(published_first)).saturating_add(won(published_second).into());
    if !matches!(first, First::Alone) && (told != u32::from(all) || wrong != 0) {
        return Err(format!(
            "control {:?}: not the order of its contention: {published_first:?}, {published_second:?}, {:?}",
            ran.run, ran.heard
        ));
    }
    Ok(())
}

/// Whose frame a control run must send first.
#[derive(Clone, Copy)]
enum First {
    Alone,
    Lane,
    Against,
}

pub(crate) fn queues(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let alone = |queue| QueueRun {
        lane: soon(queue),
        against: None,
        repeats: QUEUE_REPEATS,
        lifetime_tu: 40,
        channel: service::ChannelStays::Free,
        loser: service::Loser::Stopped,
        priorities: [service::Priorities::ONE; 2],
    };
    // The lane `queue` against queue 0: the lane's contention the shorter,
    // then queue 0's.
    let ahead = |queue| QueueRun {
        lane: soon(queue),
        against: Some(voice(0)),
        repeats: QUEUE_REPEATS,
        lifetime_tu: 40,
        channel: service::ChannelStays::Free,
        loser: service::Loser::Stopped,
        priorities: [service::Priorities::ONE; 2],
    };
    let behind = |queue| QueueRun {
        lane: late(queue),
        against: Some(soon(0)),
        repeats: QUEUE_REPEATS,
        lifetime_tu: 40,
        channel: service::ChannelStays::Free,
        loser: service::Loser::Stopped,
        priorities: [service::Priorities::ONE; 2],
    };
    // Queue 0's again, by one field of the lane's at a time.
    let behind_by = |lane| QueueRun {
        lane,
        against: Some(voice(0)),
        repeats: QUEUE_REPEATS,
        lifetime_tu: 40,
        channel: service::ChannelStays::Free,
        loser: service::Loser::Stopped,
        priorities: [service::Priorities::ONE; 2],
    };
    let sender = fresh_sender(cx, None)?;
    fresh_receiver(cx, sender)?;
    let mut runs = Vec::new();
    let mut failed = Vec::new();
    let [zero, one] = KNOWN;
    for (asked, first) in [
        (alone(zero), First::Alone),
        (alone(one), First::Alone),
        (ahead(one), First::Lane),
        (behind(one), First::Against),
        (behind_by(late_by_aifsn(one)), First::Against),
        (behind_by(late_by_slots(one)), First::Against),
    ] {
        let ran = run(cx, asked)?;
        failed.extend(control(&ran, first).err());
        runs.push(ran);
    }
    for queue in HIGH {
        for asked in [
            alone(queue),
            ahead(queue),
            behind(queue),
            behind_by(late_by_aifsn(queue)),
            behind_by(late_by_slots(queue)),
        ] {
            let ran = run(cx, asked)?;
            let goes_on = matches!(ran.sent, QueueRan::Ran { hung: None, .. });
            runs.push(ran);
            if !goes_on {
                // Queue 0 sends no more: the sender is brought up again for
                // what is left.
                fresh_sender(cx, None)?;
            }
        }
    }
    stop_receiver(cx)?;
    keep(cx, SENDER, "queues", &runs);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use service::{LaneEnds, mark};

    const RUN: QueueRun = QueueRun {
        lane: soon(4),
        against: Some(voice(0)),
        repeats: 4,
        lifetime_tu: 40,
        channel: service::ChannelStays::Free,
        loser: service::Loser::Stopped,
        priorities: [service::Priorities::ONE; 2],
    };

    #[test]
    fn the_order_is_read_repeat_by_repeat() {
        let marks = [
            mark(4, 0),
            mark(0, 0),
            mark(0, 1),
            mark(4, 1),
            mark(4, 2),
            mark(4, 3),
            mark(0, 3),
            // Another queue's, and a frame come twice.
            mark(5, 0),
            mark(4, 0),
        ];
        assert_eq!(
            heard(&RUN, &marks),
            Heard {
                lane: 4,
                against: 3,
                lane_first: 2,
                against_first: 1,
                other: 2,
            }
        );
        assert_eq!(
            heard(&RUN, &[]),
            Heard::default(),
            "silence is no frame of either"
        );
    }

    fn ran(first: Order, second: Order, heard: Heard) -> Ran {
        let ends = LaneEnds {
            completed: 4,
            ..LaneEnds::default()
        };
        Ran {
            run: RUN,
            sent: QueueRan::Ran {
                lane: ends,
                against: Some(ends),
                published_first: first,
                published_second: second,
                hung: None,
            },
            heard,
            marks: Vec::new(),
            window: service::Counts::default(),
        }
    }

    #[test]
    fn a_control_holds_only_where_the_shorter_wait_goes_first() {
        let lane = |lane| Order {
            lane,
            ..Order::default()
        };
        let heard = Heard {
            lane: 4,
            against: 4,
            lane_first: 4,
            ..Heard::default()
        };
        let whole = || ran(lane(2), lane(2), heard);
        assert_eq!(control(&whole(), First::Lane), Ok(()));
        assert!(control(&whole(), First::Against).is_err(), "the other way");
        assert!(
            control(&ran(lane(2), lane(1), heard), First::Lane).is_err(),
            "one repeat told nothing"
        );
        let swapped = Heard {
            lane_first: 3,
            against_first: 1,
            ..heard
        };
        assert!(
            control(&ran(lane(2), lane(2), swapped), First::Lane).is_err(),
            "the air's order differs from the sender's"
        );
        assert!(
            control(&ran(lane(2), lane(2), Heard::default()), First::Lane).is_err(),
            "nothing heard"
        );
        let mut unsent = whole();
        if let QueueRan::Ran { lane, .. } = &mut unsent.sent {
            lane.completed = 3;
        }
        assert!(control(&unsent, First::Lane).is_err(), "a frame not sent");
        let mut hung = whole();
        if let QueueRan::Ran { hung, .. } = &mut hung.sent {
            *hung = Some(1);
        }
        assert!(control(&hung, First::Lane).is_err(), "the queue hung");
    }
}
