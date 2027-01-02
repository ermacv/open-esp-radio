#![forbid(unsafe_code)]

//! The chip sleeps lightly and comes back, over the probe `esp32s31-light-sleep`. Its console is
//! off USB meanwhile, so nothing is asked of it: how it came back tells the harness, and what it
//! did the record that it kept. See the README.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_services_light_sleep::{AskRecord, AskRest, Last, Request, Rest, Sleep, Turns};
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

/// The record of the last request.
fn record(cx: &mut Cx<'_>) -> Result<Last, Failure> {
    cx.call(AskRecord, ANSWER)?
        .last
        .ok_or_else(|| Failure::Fail("the memory holds no record".to_owned()))
}
