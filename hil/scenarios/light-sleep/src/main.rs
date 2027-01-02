#![forbid(unsafe_code)]

//! The chip sleeps lightly and comes back, over the probe `esp32s31-light-sleep`. Its console is
//! off USB meanwhile, so nothing is asked of it: how it came back tells the harness, and what it
//! did the record that it kept. See the README.

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_services_light_sleep::{
    AskRecord, AskRest, Ended, How, Last, Part, Request, Rest, Sleep, Turns,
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
        name: "the-first-wake",
        within: Duration::from_secs(180),
        run: first_wake,
    },
    Case {
        name: "a-wake-by-the-resets-force-bits",
        within: Duration::from_secs(120),
        run: wake_forced,
    },
    Case {
        name: "the-words-of-a-deep-sleep",
        within: Duration::from_secs(60),
        run: words_alone,
    },
    Case {
        name: "a-deep-sleep-wakes",
        within: Duration::from_secs(300),
        run: deep_wake,
    },
    Case {
        name: "deep-sleeps-of-every-length",
        within: Duration::from_secs(600),
        run: lengths,
    },
    Case {
        name: "a-thousand-deep-sleeps",
        within: Duration::from_secs(600),
        run: |cx| wakes_of(cx, How::DeepWithout(Part::All), (1_000, 10)),
    },
    Case {
        name: "a-deep-sleep-without-modem-state",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::ModemState),
    },
    Case {
        name: "a-deep-sleep-without-retention",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::Retention),
    },
    Case {
        name: "a-deep-sleep-without-modem-clocks",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::ModemClocks),
    },
    Case {
        name: "a-deep-sleep-without-converter-bus",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::ConverterBus),
    },
    Case {
        name: "a-deep-sleep-without-harts-pll",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::HartsPll),
    },
    Case {
        name: "a-deep-sleep-without-forces",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::Forces),
    },
    Case {
        name: "a-deep-sleep-without-all",
        within: Duration::from_secs(120),
        run: |cx| without(cx, Part::All),
    },
    Case {
        name: "a-deep-sleep-with-two-domains-down-wakes",
        within: Duration::from_secs(300),
        run: deep_wake_domains_down,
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

/// One second: the time of every sleep here.
const A_SECOND_MS: u32 = 1_000;
/// What a sleep takes beside its time, at the most: the pattern by harts on the crystal, and its share of the waits in
/// which the watchdog is fed.
const A_SLEEP: Duration = Duration::from_millis(330);
/// The bit of the LP timer among the power unit's wake causes.
///
/// SOURCE: `soc/espressif/esp32s31/registers/dictionaries.toml`, `PMU_WAKE_SOURCE`.
const BY_THE_TIMER: u32 = 1 << 13;

/// `times` sleeps of `for_ms`, asked for as `how`: the record of them, and whether the same boot told it. One that
/// does not end is ended by the watchdog, and the next start has the record.
fn sleeps(cx: &mut Cx<'_>, how: How, (times, for_ms): (u16, u32)) -> Result<(Last, bool), Failure> {
    let asked = Sleep { times, for_ms, how };
    cx.call(asked, ANSWER)?;
    cx.leaves_its_boot(ANSWER)?;
    let each = Duration::from_millis(for_ms.into()).saturating_add(A_SLEEP);
    std::thread::sleep(each.saturating_mul(times.into()));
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

/// As [`sleeps`], and each has to be ended by its timer.
fn wakes(cx: &mut Cx<'_>, how: How, times: u16) -> Result<(), Failure> {
    wakes_of(cx, how, (times, A_SECOND_MS))
}

/// As [`wakes`], each of so many milliseconds.
fn wakes_of(cx: &mut Cx<'_>, how: How, of: (u16, u32)) -> Result<(), Failure> {
    let (last, same_boot) = sleeps(cx, how, of)?;
    if woke(&last, same_boot) {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "a sleep did not end by its timer, on the same boot {same_boot}: {last:?}"
        )))
    }
}

/// The harts stall alone, with the words that cost no depth as the vendor writes them: ten times.
fn first_wake(cx: &mut Cx<'_>) -> Result<(), Failure> {
    wakes(cx, How::ShallowReleased, 10)
}

/// The harts stall alone, and every domain is forced to stay as it is: ten times.
fn wake_forced(cx: &mut Cx<'_>) -> Result<(), Failure> {
    wakes(cx, How::Shallow, 10)
}

/// How long the words stand for a debugger, which reads them by the board's other interface meanwhile: the end of the
/// lease resets the board.
const READ_BY_A_DEBUGGER: Duration = Duration::from_secs(25);

/// All that a deep sleep writes, from a power-on, and no sleep: the words stand to be read. The power unit keeps
/// what another program wrote over every reset, so the power goes first.
fn words_alone(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.power_cycle()?;
    let (last, same_boot) = sleeps(cx, How::DeepWordsAlone, (1, A_SECOND_MS))?;
    std::thread::sleep(READ_BY_A_DEBUGGER);
    if same_boot && last.wrong == 0 {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "the program did not go on: {last:?}"
        )))
    }
}

/// The PLLs and the crystal off: once, then a hundred times.
fn deep_wake(cx: &mut Cx<'_>) -> Result<(), Failure> {
    wakes(cx, How::Deep, 1)?;
    wakes(cx, How::Deep, 100)
}

/// The same with the modem's top domain and the LP peripherals down.
fn deep_wake_domains_down(cx: &mut Cx<'_>) -> Result<(), Failure> {
    wakes(cx, How::DeepDomainsDown, 1)?;
    wakes(cx, How::DeepDomainsDown, 100)
}

/// The PLLs and the crystal off for 10 ms and for 100 ms, a hundred times each.
fn lengths(cx: &mut Cx<'_>) -> Result<(), Failure> {
    wakes_of(cx, How::DeepWithout(Part::All), (100, 10))?;
    wakes_of(cx, How::DeepWithout(Part::All), (100, 100))
}

/// The PLLs and the crystal off, with one of the vendor's words left as a power-on has it: ten times. The power goes
/// first, since the power unit keeps over a reset what an earlier case wrote.
fn without(cx: &mut Cx<'_>, part: Part) -> Result<(), Failure> {
    cx.power_cycle()?;
    wakes(cx, How::DeepWithout(part), 10)
}

/// The record of the last request.
fn record(cx: &mut Cx<'_>) -> Result<Last, Failure> {
    cx.call(AskRecord, ANSWER)?
        .last
        .ok_or_else(|| Failure::Fail("the memory holds no record".to_owned()))
}
