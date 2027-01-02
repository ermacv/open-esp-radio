#![forbid(unsafe_code)]

//! The chip sleeps lightly and comes back, over the probe `esp32s31-light-sleep`. Its console is
//! off USB meanwhile, so nothing is asked of it: how it came back tells the harness, and what it
//! did the record that it kept. See the README.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_services_light_sleep::{
    AskBoth, AskRecord, AskRest, Both, BothDid, Ended, How, Last, Request, Rest, Sleep, Turns, What,
};
use oer_protocols_hil_protocol::{GetBootStatus, ResetReason};
use oer_protocols_host_link_wire::Service as _;

const SCENARIO: Scenario = Scenario::new("light-sleep", "esp32s31-light-sleep", &[Request::KEYS]);

/// The bound of an answer, and of the console's leave behind one.
const ANSWER: Duration = Duration::from_secs(5);
/// The target of a sleep that nothing is to end: far behind the watchdog's two stages.
const TEN_MINUTES_MS: u32 = 600_000;
/// How long the board is left alone behind such a sleep: nine seconds to the watchdog's first
/// stage, four to its second, and the start behind it.
const WATCHDOG: Duration = Duration::from_secs(16);
/// How often the way home is shown.
const TURNS: usize = 3;

const CASES: &[Case] = &[
    Case {
        name: "the-way-home",
        within: Duration::from_secs(180),
        run: way_home,
    },
    Case {
        name: "the-psram-rests",
        within: Duration::from_secs(120),
        run: psram_rests,
    },
    Case {
        name: "a-shallow-sleep-wakes",
        within: Duration::from_secs(120),
        run: shallow,
    },
    Case {
        name: "a-deep-sleep-wakes",
        within: Duration::from_secs(600),
        run: |cx| {
            wakes(
                cx,
                How::Deep,
                &[(1, 1_000), (100, 10), (100, 100), (100, 1_000)],
            )
        },
    },
    Case {
        name: "an-alarm-that-falls-due-in-a-sleep-comes-once",
        within: Duration::from_secs(120),
        run: alarms,
    },
    Case {
        name: "both-harts-keep-their-memory",
        within: Duration::from_secs(300),
        run: |cx| {
            let (times, for_ms) = (1_000, 10);
            let did = both(cx, What::Pattern, (times, for_ms), Duration::from_secs(20))?;
            judged(did, did.slept == u32::from(times) && did.wrong == 0)
        },
    },
    Case {
        name: "a-wait-of-the-other-hart-falls-due-in-a-sleep",
        within: Duration::from_secs(120),
        run: |cx| {
            let did = both(cx, What::DueWithin, (100, 40), Duration::from_secs(6))?;
            // The chip sleeps until the earlier of the two deadlines, so none falls due within.
            judged(did, did.came == 100 && did.late_us <= AT_ONCE_US)?;
            let did = both(cx, What::DueFar, (100, 40), Duration::from_secs(6))?;
            judged(did, did.came == 0 && did.slept == 100)
        },
    },
    Case {
        name: "the-chip-sleeps-where-both-harts-rest",
        within: Duration::from_secs(120),
        run: |cx| {
            let did = both(cx, What::Turns, (1_000, 5), Duration::from_secs(12))?;
            judged(
                did,
                did.slept > 0 && did.worked_us >= 3_000_000 && did.late_us <= AT_ONCE_US,
            )
        },
    },
    Case {
        name: "no-wake-of-either-hart-is-slept-over",
        within: Duration::from_secs(300),
        run: |cx| {
            let did = both(cx, What::Wakes, (60_000, 5), Duration::from_secs(12))?;
            // Most answers are there before the question is asked; the rest are the meetings that it is for.
            let met = did.held.saturating_add(did.busy);
            judged(did, did.turns == 60_000 && met >= 5_000 && did.woken > 0)
        },
    },
    Case {
        name: "a-thousand-deep-sleeps-wake",
        within: Duration::from_secs(600),
        run: |cx| wakes(cx, How::Deep, &[(1_000, 10)]),
    },
];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(CASES)])
}

/// The power of the port is cut, so that the last way back is known to be one. The console goes and
/// comes back with no sleep between, and the same boot answers. Then the chip sleeps with nothing
/// to wake it, three times: the watchdog resets it, and the next start finds the record of a sleep
/// that did not end.
fn way_home(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.power_cycle()?;
    let status = cx.call(GetBootStatus, ANSWER)?;
    if status.reset_reason != ResetReason::PowerOn {
        return Err(Failure::Fail(format!(
            "the port does not cut the board's power: {status:?}"
        )));
    }
    cx.call(
        Sleep {
            times: 0,
            for_ms: 0,
            how: How::Shallow,
            alarm_ms: None,
        },
        ANSWER,
    )?;
    cx.leaves_its_boot(ANSWER)?;
    cx.console_returned()?;
    let last = record(cx)?;
    if (last.begun, last.ended) != (0, 0) {
        return Err(Failure::Fail(format!("no sleep was asked for: {last:?}")));
    }
    for turn in 1..=TURNS {
        let asked = Sleep {
            times: 1,
            for_ms: TEN_MINUTES_MS,
            how: How::Shallow,
            alarm_ms: None,
        };
        cx.call(asked, ANSWER)?;
        let began = Instant::now();
        cx.leaves_its_boot(ANSWER)?;
        cx.follow_restart_unread(WATCHDOG)?;
        let back = began.elapsed();
        let last = record(cx)?;
        let status = cx.call(GetBootStatus, ANSWER)?;
        cx.measure(
            format!("turn-{turn}"),
            serde_json::json!({
                "heard_after_ms": back.as_millis(),
                "record": last,
                "boot": status,
            }),
        );
        if (last.begun, last.ended) != (1, 0) {
            return Err(Failure::Fail(format!(
                "turn {turn}: the sleep ended and the chip was reset behind it: {last:?}"
            )));
        }
    }
    Ok(())
}

/// The rests of the PSRAM: how often and how long, in milliseconds.
const RESTS: [Rest; 2] = [
    Rest {
        times: 100,
        for_ms: 1,
    },
    Rest {
        times: 100,
        for_ms: 100,
    },
];
/// The most that a turn takes beside its rest: the pattern written and read, and the clocks.
const A_TURN: Duration = Duration::from_millis(100);

/// The program takes the PSRAM that it runs from out of its clocks and back, with no sleep between. No word of
/// the pattern is changed, and the same boot answers behind it.
fn psram_rests(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for asked in RESTS {
        cx.call(asked, ANSWER)?;
        cx.leaves_its_boot(ANSWER)?;
        let rest = Duration::from_millis(asked.for_ms.into());
        std::thread::sleep(
            rest.saturating_add(A_TURN)
                .saturating_mul(asked.times.into()),
        );
        cx.console_returned()?;
        let turns = cx
            .call(AskRest, ANSWER)?
            .last
            .ok_or_else(|| Failure::Fail("the memory holds no record".to_owned()))?;
        cx.measure(
            format!("rests-of-{}-ms", asked.for_ms),
            serde_json::json!(turns),
        );
        let whole = Turns {
            asked: asked.times,
            for_ms: asked.for_ms,
            begun: asked.times,
            ended: asked.times,
            refused: 0,
            wrong: 0,
            ..turns
        };
        if turns != whole {
            return Err(Failure::Fail(format!("the PSRAM did not rest: {turns:?}")));
        }
    }
    Ok(())
}

/// How long the program waits for a question behind its sleeps, and ends by the watchdog then.
const UNHEARD: Duration = Duration::from_secs(30);

/// What a sleep takes beside its time, at the most: the pattern written and read, and the levels. A thousand of 10 ms
/// took 21 s.
const A_SLEEP: Duration = Duration::from_millis(15);
/// From the ask to the first sleep, and from the last to the console.
const AROUND: Duration = Duration::from_secs(1);
/// The bit of the LP timer among the power unit's wake causes.
///
/// SOURCE: `soc/espressif/esp32s31/registers/dictionaries.toml`, `PMU_WAKE_SOURCE`.
const BY_THE_TIMER: u32 = 1 << 13;

/// `times` sleeps of `for_ms`, asked for as `how`: the record of them, and whether the same boot told it. One that
/// does not end is ended by the watchdog, and the next start has the record.
fn sleeps(cx: &mut Cx<'_>, how: How, of: (u16, u32)) -> Result<(Last, bool), Failure> {
    sleeps_with(cx, how, of, None)
}

/// As [`sleeps`], with an alarm armed so many milliseconds ahead before each.
fn sleeps_with(
    cx: &mut Cx<'_>,
    how: How,
    (times, for_ms): (u16, u32),
    alarm_ms: Option<u32>,
) -> Result<(Last, bool), Failure> {
    let asked = Sleep {
        times,
        for_ms,
        how,
        alarm_ms,
    };
    cx.call(asked, ANSWER)?;
    cx.leaves_its_boot(ANSWER)?;
    let each = Duration::from_millis(for_ms.into()).saturating_add(A_SLEEP);
    std::thread::sleep(AROUND.saturating_add(each.saturating_mul(times.into())));
    let same_boot = match cx.console_returned() {
        Ok(()) => true,
        Err(_) => {
            cx.follow_restart_unread(UNHEARD.saturating_add(WATCHDOG))?;
            false
        }
    };
    let last = record(cx)?;
    cx.measure(
        format!("{how:?}-{times}-of-{for_ms}-ms"),
        serde_json::json!({ "same_boot": same_boot, "record": last }),
    );
    Ok((last, same_boot))
}

/// Whether each of `last`'s sleeps was ended by its timer, on the one boot, and the PSRAM held what it held.
fn woke(last: &Last, same_boot: bool) -> bool {
    let whole = Last {
        begun: last.asked,
        ended: last.asked,
        woke: last.asked,
        refused: 0,
        outcome: Some(Ended::Woke(BY_THE_TIMER)),
        wrong: 0,
        ..*last
    };
    same_boot && *last == whole
}

/// Each of `turns`, so many sleeps of so many milliseconds, asked for as `how`: every one has to be ended by its timer.
fn wakes(cx: &mut Cx<'_>, how: How, turns: &[(u16, u32)]) -> Result<(), Failure> {
    for &of in turns {
        let (last, same_boot) = sleeps(cx, how, of)?;
        if !woke(&last, same_boot) {
            return Err(Failure::Fail(format!(
                "a sleep did not end by its timer, on the same boot {same_boot}: {last:?}"
            )));
        }
    }
    Ok(())
}

/// Ten shallow sleeps of a second. The system timer counts through each, so it is given nothing.
fn shallow(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (last, same_boot) = sleeps(cx, How::Shallow, (10, 1_000))?;
    if woke(&last, same_boot) && last.given_us == 0 {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "a sleep did not end by its timer, or the system timer was given time: {last:?}"
        )))
    }
}

/// How often each of the alarms is tried, and the length of each sleep.
const ALARMS: (u16, u32) = (20, 100);
/// How far from the sleep's end an alarm that fell due in it may come, in microseconds: the interrupts are on again at
/// once, ahead of the program's own look at the time.
const AT_ONCE_US: u32 = 100;

/// An alarm that falls due in a deep sleep comes at once behind it, and once. One that falls due a minute behind it
/// does not come.
fn alarms(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (times, for_ms) = ALARMS;
    for (alarm_ms, comes) in [(for_ms / 2, times), (60_000, 0)] {
        let (last, same_boot) = sleeps_with(cx, How::Deep, ALARMS, Some(alarm_ms))?;
        let at_once = last
            .alarm_after_us
            .is_none_or(|[_, latest]| latest <= AT_ONCE_US);
        if !woke(&last, same_boot) || last.alarms != comes || !at_once {
            return Err(Failure::Fail(format!(
                "of an alarm {alarm_ms} ms ahead of a sleep of {for_ms} ms, {comes} were to come: {last:?}"
            )));
        }
    }
    Ok(())
}

/// Both harts at work as `what` says, `times` turns with sleeps of `for_ms` at the most, in `takes`: what came of it.
fn both(
    cx: &mut Cx<'_>,
    what: What,
    (times, for_ms): (u16, u32),
    takes: Duration,
) -> Result<BothDid, Failure> {
    let asked = Both {
        what,
        times,
        for_ms,
    };
    cx.call(asked, ANSWER)?;
    cx.leaves_its_boot(ANSWER)?;
    std::thread::sleep(AROUND.saturating_add(takes));
    if let Err(failure) = cx.console_returned() {
        cx.follow_restart_unread(UNHEARD.saturating_add(WATCHDOG))?;
        let last = record(cx)?;
        cx.measure(format!("{what:?}-{times}-record"), serde_json::json!(last));
        return Err(failure);
    }
    let did = cx.call(AskBoth, ANSWER)?;
    cx.measure(format!("{what:?}-{times}"), serde_json::json!(did));
    Ok(did)
}

/// Whatever was asked: hart 1 was never held at work, and no wake of either hart was slept over.
fn judged(did: BothDid, whole: bool) -> Result<(), Failure> {
    if whole && did.overlaps == 0 && did.lost == [0; 2] && did.wrong == 0 {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "the harts did not rest together: {did:?}"
        )))
    }
}

/// The record of the last request.
fn record(cx: &mut Cx<'_>) -> Result<Last, Failure> {
    cx.call(AskRecord, ANSWER)?
        .last
        .ok_or_else(|| Failure::Fail("the memory holds no record".to_owned()))
}
