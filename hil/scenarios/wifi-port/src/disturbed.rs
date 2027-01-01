//! The port whose MAC the probe disturbs: chains that find no free channel, and one that has no end.

use oer_hil_host_harness::Posted;
use oer_hil_services_wifi_port::{
    Disturb, Disturbance, Disturbed, Looks, MemoryWatched, SendWithoutAnEnd, TakenBack, WatchMemory,
};

use super::{
    AP, Category, Cause, Cx, FRAMES, Failure, Key, Long, Pace, Protection, Reinstall, Reinstalled,
    STATIONS, STEP, Send, Sent, Stop, Stopped, StoppedBy, Traffic, afresh, boot, check, every_way,
    keep, link_up, meet, take,
};

/// The chains of each queue that are held.
const HELD: u16 = 20;
/// How often the port is stopped with a chain that has no end.
const TIMES: u32 = 10;

fn disturbs(cx: &mut Cx<'_>, role: &str, by: Disturbance) -> Result<(), Failure> {
    let answer = cx.device(role)?.call(Disturb { by }, STEP)?;
    keep(cx, role, "disturbed", &answer);
    check(
        matches!(answer, Disturbed::Written { .. }),
        format!("{role}: {by:?}: {answer:?}"),
    )
}

const fn to_the_first(first: u16, frames: u16, category: Category) -> Send {
    Send {
        to: 0,
        first,
        frames,
        long: Long::Short,
        pace: Pace::AtOnce,
        category,
    }
}

/// Twenty chains of each of the four data queues, each with the channel held: the port takes every one back by its queue's
/// timeout edge, whose sequence lets the channel go, and misses none. Then two hundred frames go by that queue.
pub(super) fn timeouts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    boot(cx)?;
    link_up(cx, Traffic::Qos)?;
    for category in [
        Category::Background,
        Category::BestEffort,
        Category::Video,
        Category::Voice,
    ] {
        let before = taken_back(cx, b)?;
        for number in 0..HELD {
            disturbs(cx, b, Disturbance::Held)?;
            let sent = cx
                .device(b)?
                .call(to_the_first(number, 1, category), STEP)?;
            keep(cx, b, &format!("held/{category:?}/{number}"), &sent);
            check(
                // One whose frame's time was over by then is told as lost, and nobody waits for it any more.
                match sent {
                    Sent::Sent(settled) => settled.withdrawn >= 1,
                    Sent::Hung(settled) => settled.withdrawn >= 1 && settled.lost == 1,
                    Sent::NeedsStop(_) | Sent::Refused(_) => false,
                },
                format!("{category:?}: a chain that was held: {sent:?}"),
            )?;
        }
        let behind = taken_back(cx, b)?;
        let (edges, missed) = (
            behind.timed_out.wrapping_sub(before.timed_out),
            behind.edge_missed.wrapping_sub(before.edge_missed),
        );
        check(
            edges >= u32::from(HELD) && missed == 0,
            format!("{category:?}: {edges} by the edge of {HELD}, and {missed} without one"),
        )?;
        disturbs(cx, b, Disturbance::Free)?;
        let sent = cx
            .device(b)?
            .call(to_the_first(0, FRAMES, category), STEP)?;
        keep(cx, b, &format!("behind/{category:?}"), &sent);
        check(
            matches!(sent, Sent::Sent(settled) if settled.acknowledged == FRAMES),
            format!("{category:?}: behind the edges: {sent:?}"),
        )?;
    }
    super::all_stop(cx)
}

fn taken_back(cx: &mut Cx<'_>, role: &str) -> Result<TakenBack, Failure> {
    let received = take(cx, role)?;
    keep(cx, role, "taken-back", &received.taken_back);
    Ok(received.taken_back)
}

/// Frames of `b` while the access point sends to it, until one of its chains was on the air as the word took the end of it:
/// what the access point sends yet, and what `b`'s frames came to. A chain that was not on the air is taken back as on a
/// busy channel, and the word is written back for the next try. SOURCE: HW_WIFIMAC_CCA_PAIR_OF_A_CHAIN_ON_THE_AIR_20270101.
fn without_an_end(cx: &mut Cx<'_>, b: &str) -> Result<(Posted<Send>, Sent), Failure> {
    const TRIES: u32 = 40;
    for _ in 0..TRIES {
        // Some four seconds.
        let posted = cx.device(AP)?.post(Send {
            pace: Pace::Every { micros: 20_000 },
            ..to_the_first(0, FRAMES, Category::BestEffort)
        })?;
        let sent = cx
            .device(b)?
            .call(SendWithoutAnEnd { to: 0, frames: 60 }, STEP)?;
        keep(cx, b, "without-an-end", &sent);
        if let Sent::NeedsStop(_) = sent {
            return Ok((posted, sent));
        }
        disturbs(cx, b, Disturbance::Ends)?;
        cx.device(AP)?.wait(posted, STEP)?;
    }
    Err(Failure::NotJudged(
        Cause::Evidence,
        "no chain was on the air as the word was written".to_owned(),
    ))
}

/// A chain of `b` has no end, and its port asks for the stop, while the access point sends to it all the time. The
/// installation is released, and for a second nobody writes to its memory. Ten times, and behind each every frame goes.
pub(super) fn stop_without_an_end(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, other] = STATIONS;
    afresh(cx, Protection::Open)?;
    every_way(cx, 0, "before")?;
    for time in 0..TIMES {
        // Some four seconds.
        let (posted, sent) = without_an_end(cx, b)?;
        let stopped = cx.device(b)?.call(Stop {}, STEP)?;
        keep(cx, b, "stopped", &(sent, stopped));
        check(
            matches!(sent, Sent::NeedsStop(_))
                && matches!(
                    stopped,
                    Stopped::Stopped {
                        home: true,
                        by: StoppedBy::Port,
                        ..
                    }
                ),
            format!("{time}: a chain without an end: {sent:?}, {stopped:?}"),
        )?;
        let answer = cx.device(b)?.call(Reinstall {}, STEP)?;
        check(
            matches!(answer, Reinstalled::Released { .. }),
            format!("{time}: {answer:?}"),
        )?;
        for (look, spoiled) in [(Looks::AtItself, 0), (Looks::AtOneSpoiled, 1)] {
            let watched = cx.device(b)?.call(WatchMemory { look }, STEP)?;
            keep(cx, b, &format!("memory/{look:?}"), &watched);
            check(
                matches!(
                    watched,
                    MemoryWatched::Watched { changed, .. } if changed == [spoiled; 4]
                ),
                format!("{time}: {look:?}: {watched:?}"),
            )?;
        }
        // Nobody answers those behind the stop.
        let meanwhile = cx.device(AP)?.wait(posted, STEP)?;
        keep(cx, AP, "meanwhile", &meanwhile);
        check(
            !matches!(meanwhile, Sent::Refused(_)),
            format!("{time}: the access point meanwhile: {meanwhile:?}"),
        )?;
        for role in [AP, other] {
            cx.device(role)?.call(Stop {}, STEP)?;
        }
        meet(cx, Protection::Sealed(Key::First))?;
        every_way(cx, 0, &format!("behind-{time}"))?;
    }
    super::all_stop(cx)
}
