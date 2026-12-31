#![forbid(unsafe_code)]

//! The second hart, over the probe `esp32s31-hart-1`: tasks on two harts wake each
//! other, the one's misses are served while the other polls, both wait for the same instants, hart 1's runs end and begin
//! again, two harts that trap at once leave one record, a line without a handler is closed at its first interrupt, and a hart that hangs is noticed by the program, and one that locks with the other stopped by the watchdog. See the README.

use std::time::{Duration, Instant};

use oer_board_host_link::CallError;
use oer_hil_host_harness::{Case, Cause, CrashChain, Cx, Failure, Scenario};
use oer_hil_services_hart_1::{
    Arbitration, COPY_READS, Clock, Clocked, Code, Copied, Copy, CopyEnd, Crash, Cross, Crossed,
    Door, Entered, Form, Hang, Harts, Held, Hold, Kept, LOWER_LEVEL, Level, Lies, Lock, Looks,
    MOST_APART_MICROS, MOST_KEPT, MOST_READS, Miss, Missed, NESTED_IN, OPENED, Other, PANICS_IN,
    Peer, REST_STALLED_WHEN_RUNG, RUNG_LATER, RUNG_NEVER, RUNG_PASSED, Ran, ReadBy, Request, Ring,
    RingBoth, Rung, RungBoth, Runs, SILENT, STRAY_LINE, Side, Span, Spoil, State, Stop, Stray,
    Strayed, Text, TextLies, TextLines, TextRan, Then, Together, TrapBoth, UPKEEPS, Upkeep, Wait,
    Waited, WaitsBy, Walk, WalkBy, Walked, Way, Which, Whole, Window, Windowed, Work, Wrong, Wrote,
};
use oer_portable_machine_riscv::{TrapCause, clic};
use oer_protocols_hil_protocol::{BootEvidence, End, GetBootStatus, ResetReason, Stood};
use oer_protocols_host_link_wire::Service as _;

const SCENARIO: Scenario = Scenario::new("hart-1", "esp32s31-hart-1", &[Request::KEYS]);

/// The bound of an answer: the device ends a run that takes longer.
const ANSWER: Duration = Duration::from_secs(10);
/// The runs, and the questions each hart asks in one. Of each question the one hart
/// wakes the other, and of its answer the other the one: a million wakes each way.
const RUNS: u32 = 10;
const ROUNDS: u32 = 50_000;
const WAKES: u32 = RUNS * ROUNDS * 2;
/// The share of the wakes that must have crossed: an end that finds its value before it
/// waits needs none.
const CROSSED: u32 = WAKES / 2;
/// A question takes microseconds. A wake that is lost is made up by the next interrupt
/// of its hart, whose next certain one is the program's own question a tenth of a second
/// later.
const LOST: Duration = Duration::from_millis(5);

/// The runs in which hart 1 asks the task of a level of hart 0, and the questions of each.
const LEVEL_RUNS: u32 = 3;
const LEVEL_ROUNDS: u32 = 100_000;

/// The runs of reads in each arbitration.
const WALKS: usize = 16;
/// A line of the PSRAM comes in about a microsecond, and an interrupt's handler may lie
/// in a read. A starved read, which others saw in the arbitration that every image has,
/// waited up to a millisecond (esp-idf's issue 19682), or its hart took an access fault
/// after 65 535 cycles.
const STARVED: Duration = Duration::from_micros(20);

/// The time that a record of the link tells in microseconds.
fn micros(told: u32) -> Duration {
    Duration::from_micros(told.into())
}

/// The runs in which both harts read the counter, and hart 0's reads in one.
const CLOCKS: usize = 8;
const READS: u32 = 250_000;

/// The bits that each pass over the whole PSRAM turns of a word's own pattern: two pairs of
/// complements, so that every bit of the memory holds both its values, twice.
const MIXES: [u32; 4] = [0, u32::MAX, 0x5a5a_a5a5, 0xa5a5_5a5a];
/// The board's PSRAM.
const PSRAM: u32 = 16 << 20;

/// The requests for waits, and the waits of a waiter in one, which take some four seconds: by
/// one waiter a hart, then by eight, a million waits a hart.
const WAITS: [(Together, u32); 2] = [(Together::One, 2), (Together::Eight, 32)];
const WAIT_ROUNDS: u32 = 4_000;

/// The runs that end and begin again.
const RESTARTS: u32 = 100;
/// The runs whose end hart 0 looks for without rest.
const LOOKS: u32 = 100_000;

/// The times both harts trap at one instant, and the most while a hart never came first: one
/// may be the slower by its place in the program.
const TRAPS: usize = 20;
const MOST_TRAPS: usize = 60;
/// The cause that a hart reads whose own path reset the chip. The other hart reads `0x0c`, by
/// which that path reset it before, or this too, where the chip's reset wrote over it.
const RESET_THE_CHIP: u8 = 0x03;
/// The RTC watchdog's reset of its whole domain, which alone has hart 0 go on after hart 1
/// stopped it.
const WATCHDOG_OF_ALL: u8 = 0x10;
/// Its reset of the harts' system, at its first stage.
const WATCHDOG_OF_THE_SYSTEM: u8 = 0x09;
/// How long after the order the next start answers where that stage is enough: nine seconds after the
/// last feed, which came up to a second before the order.
const FIRST_STAGE: core::ops::RangeInclusive<Duration> =
    Duration::from_millis(7_900)..=Duration::from_millis(11_000);
/// How long after the order the next start answers: the watchdog's first stage nine seconds
/// after the last feed, which came up to a second before the order, its second four later,
/// the board's return to USB, some 1.6 s, the harness's pause between two looks for it, and a
/// start of less than half a second.
const BOTH_STAGES: core::ops::RangeInclusive<Duration> =
    Duration::from_millis(11_900)..=Duration::from_millis(16_000);
/// The next start answers within it where a fatal path reset the chip itself: the watchdog's first
/// stage comes eight seconds after the order at the earliest.
const AT_ONCE: Duration = Duration::from_secs(5);
/// By how much nearer or farther the next panic is asked.
const AHEAD_STEP: i32 = 2;

const CASES: &[Case] = &[
    Case {
        name: "wakes-cross",
        within: Duration::from_secs(120),
        run: wakes_cross,
    },
    Case {
        name: "the-doors-words",
        within: Duration::from_secs(120),
        run: the_doors_words,
    },
    Case {
        name: "a-door-by-the-pending-byte",
        within: Duration::from_secs(120),
        run: |cx| a_door(cx, Door::Pend),
    },
    Case {
        name: "a-door-by-msip",
        within: Duration::from_secs(120),
        run: |cx| a_door(cx, Door::Msip),
    },
    Case {
        name: "a-door-by-from-cpu",
        within: Duration::from_secs(120),
        run: |cx| a_door(cx, Door::FromCpu),
    },
    Case {
        name: "both-harts-ring",
        within: Duration::from_secs(120),
        run: both_harts_ring,
    },
    Case {
        name: "level-woken-across",
        within: Duration::from_secs(120),
        run: a_level_is_woken_across,
    },
    Case {
        name: "misses-beside-a-polling-hart",
        within: Duration::from_secs(120),
        run: misses_beside_a_polling_hart,
    },
    Case {
        name: "both-harts-read-the-clock",
        within: Duration::from_secs(120),
        run: both_harts_read_the_clock,
    },
    Case {
        name: "a-walk-beside-a-walk",
        within: Duration::from_secs(120),
        run: a_walk_beside_a_walk,
    },
    Case {
        name: "harts-beside-the-dma",
        within: Duration::from_secs(120),
        run: harts_beside_the_dma,
    },
    Case {
        name: "the-cache-s-upkeep",
        within: Duration::from_secs(120),
        run: the_cache_s_upkeep,
    },
    Case {
        name: "a-text-copied-and-summed",
        within: Duration::from_secs(120),
        run: a_text_copied_and_summed,
    },
    Case {
        name: "both-harts-write-the-whole-psram",
        within: Duration::from_secs(120),
        run: both_harts_write_the_whole_psram,
    },
    Case {
        name: "both-harts-wait",
        // Its waits took 137 s.
        within: Duration::from_secs(180),
        run: both_harts_wait,
    },
    Case {
        name: "starts-ends-and-starts",
        within: Duration::from_secs(120),
        run: starts_ends_and_starts,
    },
    Case {
        name: "ends-under-a-looking-hart",
        within: Duration::from_secs(120),
        run: ends_under_a_looking_hart,
    },
    Case {
        name: "a-line-without-a-handler",
        within: Duration::from_secs(120),
        run: a_line_without_a_handler,
    },
    Case {
        name: "both-harts-trap",
        within: Duration::from_secs(120),
        run: both_harts_trap,
    },
    Case {
        name: "a-panic-beside-a-trap",
        within: Duration::from_secs(120),
        run: a_panic_beside_a_trap,
    },
    Case {
        name: "a-stop-that-is-refused",
        within: Duration::from_secs(120),
        run: a_stop_that_is_refused,
    },
    Case {
        name: "a-resting-hart-is-stalled",
        within: Duration::from_secs(120),
        run: a_resting_hart_is_stalled,
    },
    Case {
        name: "a-trap-in-nested-interrupts",
        within: Duration::from_secs(120),
        run: a_trap_in_nested_interrupts,
    },
    Case {
        name: "nested-interrupts-that-lock",
        within: Duration::from_secs(120),
        run: nested_interrupts_that_lock,
    },
    Case {
        name: "hart-1-stops-hart-0-and-locks",
        within: Duration::from_secs(120),
        run: hart_1_stops_hart_0_and_locks,
    },
    Case {
        name: "a-hart-that-hangs",
        within: Duration::from_secs(120),
        run: a_hart_that_hangs,
    },
    // Last: each may end the program by a fault.
    Case {
        name: "a-held-hart-is-rung",
        within: Duration::from_secs(120),
        run: a_held_hart_is_rung,
    },
];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(CASES)])
}

/// What all runs together say.
fn sum(runs: &[Crossed]) -> Crossed {
    let most = |of: fn(&Crossed) -> u32| runs.iter().map(of).max().unwrap_or(0);
    let all = |of: fn(&Crossed) -> u32| runs.iter().map(of).sum();
    Crossed {
        to_hart0: all(|run| run.to_hart0),
        to_hart1: all(|run| run.to_hart1),
        wrong: all(|run| run.wrong),
        slowest0_micros: most(|run| run.slowest0_micros),
        slowest1_micros: most(|run| run.slowest1_micros),
        took_micros: all(|run| run.took_micros),
    }
}

/// Why the runs do not show that every wake came; none where they do.
fn doubt(all: &Crossed) -> Option<String> {
    if all.wrong > 0 {
        return Some(format!("{} answers were not their question's", all.wrong));
    }
    let slowest = [all.slowest0_micros, all.slowest1_micros].map(micros);
    if slowest.iter().any(|took| *took >= LOST) {
        return Some(format!(
            "a question took as long as a lost wake: {slowest:?} on harts 0 and 1"
        ));
    }
    (all.to_hart0.min(all.to_hart1) < CROSSED).then(|| {
        format!(
            "too few wakes crossed to say: {} to hart 0, {} to hart 1, of {WAKES}",
            all.to_hart0, all.to_hart1
        )
    })
}

fn wakes_cross(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        runs.push(cx.call(Cross { rounds: ROUNDS }, ANSWER)?);
    }
    let all = sum(&runs);
    cx.measure(
        "wakes",
        serde_json::json!({
            "to_hart0": all.to_hart0,
            "to_hart1": all.to_hart1,
            "wrong": all.wrong,
            "slowest0_micros": all.slowest0_micros,
            "slowest1_micros": all.slowest1_micros,
            "took_micros": all.took_micros,
        }),
    );
    doubt(&all).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// The rings of a hart in one state, and the rounds of each hart when both ring.
const RINGS: u32 = 1_000;
const BOTH_ROUNDS: u32 = 100_000;
const BOTH_RUNS: u32 = 3;
const DOORS: [Door; 3] = [Door::Msip, Door::Pend, Door::FromCpu];
const STATES: [State; 5] = [
    State::Rests,
    State::Computes,
    State::Below,
    State::Inside,
    State::Masked,
];

/// The pending bit of a line's four bytes.
const PENDS: u32 = 1;

/// Why the words of the doors are not as the P4's manual has them; none where they are.
fn other_words(told: &Windowed) -> Option<String> {
    let Windowed {
        before,
        raised,
        lowered,
        after_first,
        after_last,
    } = told;
    if ![before, raised, lowered].iter().all(|look| look.answered) {
        return Some(String::from("hart 1 did not read its words"));
    }
    if [before, raised, lowered].iter().any(|look| look.unlike > 0) {
        return Some(format!(
            "the window does not show hart 1's lines: {told:x?}"
        ));
    }
    if [raised.own, raised.other, raised.theirs, raised.line & PENDS] != [before.own, 1, 1, PENDS]
        || raised.own_line != before.own_line
    {
        return Some(format!(
            "a 1 did not raise line 3 of hart 1 alone: {raised:x?}"
        ));
    }
    if [lowered.other, lowered.theirs, lowered.line & PENDS] != [0, 0, 0] {
        return Some(format!("a 0 did not lower it: {lowered:x?}"));
    }
    (*after_first < 0 || *after_last > 0)
        .then(|| format!("the harts read two counts: {after_first} and {after_last}"))
}

fn the_doors_words(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let told = cx.call(Window, ANSWER)?;
    cx.measure("words", serde_json::json!(format!("{told:x?}")));
    other_words(&told).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// Why the rings do not show that each was one entry, at its time; none where they do.
fn a_wrong_ring(asked: Ring, rung: &Rung) -> Option<String> {
    let twice = if matches!(asked.state, State::Inside) {
        2
    } else {
        1
    };
    let due = asked.rounds.saturating_mul(twice);
    (rung.rings != due
        || rung.entries != due
        || [rung.silent, rung.early, rung.unseen, rung.differing] != [0; 4]
        || rung.stopped)
        .then(|| format!("{asked:?}: {rung:?}"))
}

fn a_door(cx: &mut Cx<'_>, door: Door) -> Result<(), Failure> {
    let mut wrong = Vec::new();
    for target in [Which::Hart1, Which::Hart0] {
        for state in STATES {
            let asked = Ring {
                target,
                door,
                state,
                rounds: RINGS,
            };
            let rung = cx.call(asked, ANSWER)?;
            let span = |span: Span| [span.least, span.mean, span.most];
            cx.measure(
                format!("{door:?}/{target:?}/{state:?}").to_lowercase(),
                serde_json::json!({
                    "rings": rung.rings,
                    "entries": rung.entries,
                    "silent": rung.silent,
                    "early": rung.early,
                    "unseen": rung.unseen,
                    "differing": rung.differing,
                    "stopped": rung.stopped,
                    "store_cycles": span(rung.store),
                    "read_cycles": span(rung.read),
                    "entered_cycles": span(rung.entered),
                }),
            );
            wrong.extend(a_wrong_ring(asked, &rung));
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(wrong.join("; ")))
    }
}

/// Why a run of both harts lost a wake, or moved a line; none where it did not.
fn a_lost_ring(door: Door, both: &RungBoth) -> Option<String> {
    [both.hart0, both.hart1]
        .iter()
        .any(|half| {
            half.lost > 0
                || half.differing > 0
                || half.pends != BOTH_ROUNDS
                || half.beside != half.pends
        })
        .then(|| format!("{door:?}: {both:?}"))
}

fn both_harts_ring(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut wrong = Vec::new();
    for run in 0..BOTH_RUNS {
        for door in DOORS {
            let asked = RingBoth {
                door,
                rounds: BOTH_ROUNDS,
                seed: 0x9e37_79b9_u32.wrapping_mul(run.wrapping_add(1)),
            };
            let both = cx.call(asked, ANSWER)?;
            cx.measure(
                format!("both/{door:?}/{run}").to_lowercase(),
                serde_json::json!(format!("{both:?}")),
            );
            wrong.extend(a_lost_ring(door, &both));
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(wrong.join("; ")))
    }
}

/// Whether the program ended as one that rang a held hart does: by its own word, or by a fault
/// of hart 0. Which it is is a record.
fn an_end_of_a_held_ring(end: &End) -> bool {
    match end {
        End::Program { reason } => [RUNG_LATER, RUNG_NEVER, RUNG_PASSED].contains(&reason.as_str()),
        End::Exception { .. } => true,
        _ => false,
    }
}

fn a_held_hart_is_rung(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut wrong = Vec::new();
    for way in [Held::Stalled, Held::Parked] {
        for door in DOORS {
            cx.call(Hold { way, door }, ANSWER)?;
            cx.leaves_its_boot(BOTH_STAGES.end().saturating_add(ANSWER))?;
            cx.follow_restart()?;
            let told = cx.call(GetBootStatus, ANSWER)?;
            cx.measure(
                format!("held/{way:?}/{door:?}").to_lowercase(),
                serde_json::json!({
                    "cause": told.raw_reset_reason,
                    "stood": format!("{:x?}", told.stood),
                    "end": format!("{:x?}", told.end),
                }),
            );
            if !an_end_of_a_held_ring(&told.end) {
                wrong.push(format!("{way:?} by {door:?}: {:?}", told.end));
            }
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(wrong.join("; ")))
    }
}

/// Why the runs do not show that every wake of the level's task came; none where they do.
fn doubt_of_a_level(runs: &[Entered]) -> Option<String> {
    for run in runs {
        if run.wrong > 0 {
            return Some(format!("{} answers were not their question's", run.wrong));
        }
        let longest = micros(run.longest_micros);
        if longest >= LOST {
            return Some(format!("a wake took as long as a lost one: {longest:?}"));
        }
        if run.wakes < LEVEL_ROUNDS / 2 {
            return Some(format!(
                "too few wakes crossed to say: {} of {LEVEL_ROUNDS}",
                run.wakes
            ));
        }
    }
    None
}

fn a_level_is_woken_across(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut runs = Vec::new();
    for _ in 0..LEVEL_RUNS {
        let rounds = LEVEL_ROUNDS;
        runs.push(cx.call(Level { rounds }, ANSWER)?);
    }
    let of = |value: fn(&Entered) -> u64| runs.iter().map(value).collect::<Vec<_>>();
    cx.measure(
        "level-wakes",
        serde_json::json!({
            "wakes": of(|run| u64::from(run.wakes)),
            "wrong": of(|run| u64::from(run.wrong)),
            "longest_micros": of(|run| u64::from(run.longest_micros)),
            "all_micros": of(|run| u64::from(run.all_micros)),
        }),
    );
    doubt_of_a_level(&runs).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// The longest read of a run; none where the run says nothing of time.
fn longest(run: &Missed) -> Option<Duration> {
    let nanos = micros(run.took_micros)
        .as_nanos()
        .checked_mul(run.longest_cycles.into())?
        .checked_div(run.cycles.into())?;
    u64::try_from(nanos).ok().map(Duration::from_nanos)
}

/// What the runs in one arbitration gave.
#[derive(Debug, Default)]
struct Walks {
    runs: Vec<Missed>,
    /// The device started again in one more.
    restarted: bool,
}

impl Walks {
    fn longest(&self) -> Option<Duration> {
        self.runs.iter().filter_map(longest).max()
    }

    /// Why these runs do not show that the arbitration serves both harts; none where they
    /// do.
    fn doubt(&self) -> Option<String> {
        if self.restarted {
            return Some(String::from("the device started again"));
        }
        if self.runs.iter().any(|run| run.lies != Lies::Psram) {
            return Some(String::from(
                "hart 1's word or hart 0's memory does not lie in the PSRAM",
            ));
        }
        let whole = |run: &Missed| run.reads == MOST_READS && run.polled_cycles >= run.cycles;
        if self.runs.len() != WALKS || !self.runs.iter().all(whole) {
            return Some(String::from(
                "a run is short, or hart 1 did not poll through it",
            ));
        }
        match self.longest() {
            Some(longest) if longest < STARVED => None,
            Some(longest) => Some(format!("a read was kept waiting: {longest:?}")),
            None => Some(String::from("a run says nothing of time")),
        }
    }
}

/// Runs of reads in `arbitration`, until the device starts again or all are over.
fn walks(cx: &mut Cx<'_>, arbitration: Arbitration) -> Result<Walks, Failure> {
    let mut walks = Walks::default();
    for _ in 0..WALKS {
        let asked = Miss {
            arbitration,
            reads: MOST_READS,
        };
        match cx.device("dut")?.request(asked, ANSWER) {
            Ok(run) => walks.runs.push(run),
            Err(CallError::Rebooted { .. }) => {
                walks.restarted = true;
                cx.follow_restart()?;
                let told = cx.call(GetBootStatus, ANSWER)?;
                cx.measure("told", serde_json::json!(format!("{:?}", told.end)));
                break;
            }
            Err(error) => {
                return Err(Failure::NotJudged(
                    Cause::Link,
                    format!("{arbitration:?}: {error}"),
                ));
            }
        }
    }
    let of = |value: fn(&Missed) -> u64| walks.runs.iter().map(value).collect::<Vec<_>>();
    cx.measure(
        format!("misses-{arbitration:?}").to_lowercase(),
        serde_json::json!({
            "restarted": walks.restarted,
            "longest_nanos": walks.runs.iter().map(|run| longest(run).and_then(|read| u64::try_from(read.as_nanos()).ok())).collect::<Vec<_>>(),
            "longest_cycles": of(|run| u64::from(run.longest_cycles)),
            "cycles": of(|run| run.cycles),
            "took_micros": of(|run| u64::from(run.took_micros)),
            "polled_cycles": of(|run| run.polled_cycles),
            "polled": walks.runs.first().map(|run| format!("{:#010x}", run.polled)),
            "walked": walks.runs.first().map(|run| format!("{:#010x}", run.walked)),
        }),
    );
    Ok(walks)
}

fn misses_beside_a_polling_hart(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let image = walks(cx, Arbitration::Image)?;
    // What the held one does is a record, to compare with: it is no image's.
    walks(cx, Arbitration::Held)?;
    image.doubt().map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// Why the runs do not show that the clock is one for both harts; none where they do.
fn two_times(runs: &[Clocked]) -> Option<String> {
    for run in runs {
        for (hart, read) in [("hart 0", run.hart0), ("hart 1", run.hart1)] {
            if read.back > 0 || read.behind > 0 || read.ahead > 0 {
                return Some(format!("{hart} read a time that was not: {read:?}"));
            }
        }
        // Hart 1 begins before hart 0 and ends after it, at much the same pace.
        if run.hart0.reads != READS || run.hart1.reads < READS / 2 {
            return Some(format!("too few reads side by side to say: {run:?}"));
        }
    }
    None
}

fn both_harts_read_the_clock(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut runs = Vec::new();
    for _ in 0..CLOCKS {
        runs.push(cx.call(Clock { reads: READS }, ANSWER)?);
    }
    for (hart, of) in [
        ("hart0", (|run| run.hart0) as fn(&Clocked) -> ReadBy),
        ("hart1", |run| run.hart1),
    ] {
        let all =
            |value: fn(&ReadBy) -> u32| runs.iter().map(|run| value(&of(run))).collect::<Vec<_>>();
        cx.measure(
            format!("clock/{hart}"),
            serde_json::json!({
                "reads": all(|read| read.reads),
                "unverified": all(|read| read.unverified),
                "back": all(|read| read.back),
                "behind": all(|read| read.behind),
                "ahead": all(|read| read.ahead),
                "longest_cycles": all(|read| read.longest_cycles),
            }),
        );
    }
    two_times(&runs).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// Why a run does not show that each hart's alarm is its own; none where it does.
fn a_wait_astray(together: Together, run: &Waited) -> Option<String> {
    let waits = match together {
        Together::One => WAIT_ROUNDS,
        Together::Eight => WAIT_ROUNDS.saturating_mul(8),
    };
    [("hart 0", run.hart0), ("hart 1", run.hart1)]
        .into_iter()
        .find(|(_, by)| by.waits != waits || by.early > 0 || by.late > 0)
        .map(|(hart, by)| format!("{together:?}: {hart} did not wait as asked: {by:?}"))
}

fn both_harts_wait(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (together, requests) in WAITS {
        let mut runs = Vec::new();
        for seed in 0..requests {
            let asked = Wait {
                together,
                rounds: WAIT_ROUNDS,
                seed: seed.wrapping_mul(0x9e37_79b9).wrapping_add(1),
            };
            runs.push(cx.call(asked, ANSWER)?);
        }
        let all = |of: fn(&Waited) -> WaitsBy| {
            let each = || runs.iter().map(of);
            serde_json::json!({
                "waits": each().map(|by| by.waits).sum::<u32>(),
                "early": each().map(|by| by.early).sum::<u32>(),
                "late": each().map(|by| by.late).sum::<u32>(),
                "latest_micros": each().map(|by| by.latest_micros).collect::<Vec<_>>(),
            })
        };
        cx.measure(
            format!("waits-{together:?}").to_lowercase(),
            serde_json::json!({ "hart0": all(|run| run.hart0), "hart1": all(|run| run.hart1) }),
        );
        if let Some(why) = runs.iter().find_map(|run| a_wait_astray(together, run)) {
            return Err(Failure::Fail(why));
        }
    }
    Ok(())
}

/// Why a walk says nothing of the PSRAM or of the other hart; none where it does.
fn no_walk(other: Other, run: &Walked) -> Option<String> {
    let beside = match (other, run.hart1) {
        (Other::Rests, None) => true,
        (Other::Walks, Some(walk)) => walk.cycles >= run.hart0.cycles,
        _ => false,
    };
    (run.lies != Lies::Psram || run.hart0.reads != MOST_READS || !beside)
        .then(|| format!("{other:?}: {run:?}"))
}

/// The cycles of one read of a walk, in hundredths.
fn a_read(walk: WalkBy) -> Option<u64> {
    walk.cycles.checked_mul(100)?.checked_div(walk.reads.into())
}

/// What a second hart costs the first is a record: no run says how much it may.
fn a_walk_beside_a_walk(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // In turn, so that what drifts drifts in both.
    let mut walks = [(Other::Rests, Vec::new()), (Other::Walks, Vec::new())];
    for _ in 0..WALKS {
        for (other, runs) in &mut walks {
            let asked = Walk {
                other: *other,
                reads: MOST_READS,
            };
            let run = cx.call(asked, ANSWER)?;
            if let Some(why) = no_walk(*other, &run) {
                return Err(Failure::Fail(why));
            }
            runs.push(run);
        }
    }
    for (other, runs) in &walks {
        let hart1 = || runs.iter().filter_map(|run| run.hart1);
        cx.measure(
            format!("walk-{other:?}").to_lowercase(),
            serde_json::json!({
                "hart0_hundredths_a_read": runs.iter().map(|run| a_read(run.hart0)).collect::<Vec<_>>(),
                "hart0_longest_cycles": runs.iter().map(|run| run.hart0.longest_cycles).max(),
                "hart1_hundredths_a_read": hart1().map(a_read).collect::<Vec<_>>(),
                "hart1_longest_cycles": hart1().map(|walk| walk.longest_cycles).max(),
            }),
        );
    }
    Ok(())
}

const WAYS: [Way; 3] = [Way::SramToPsram, Way::PsramToSram, Way::WithinPsram];
/// How often each way is copied beside each work of the harts.
const COPIES: usize = 12;

/// Why a copy says nothing of what it cost, or shows that its data are not whole; none
/// where neither.
fn no_copy(asked: Copy, run: &Copied) -> Option<String> {
    let behind = !matches!(asked.way, Way::PsramToSram);
    let harts = match (asked.harts, run.hart0, run.hart1) {
        // What was read before the copy is in the cache still, where nothing was loaded
        // since: some of it is old, or the drop has nothing to do here.
        (Harts::Rest, None, None) => (run.stale > 0) == behind,
        (Harts::Hart0Walks, Some(hart0), None) => hart0.reads == COPY_READS && run.outlasted,
        (Harts::BothWalk, Some(hart0), Some(hart1)) => {
            hart0.reads == COPY_READS && run.outlasted && hart1.cycles >= hart0.cycles
        }
        _ => false,
    };
    let whole = run.end == CopyEnd::Whole && run.wrong == 0 && run.beside == 0 && run.octets > 0;
    (run.lies != Lies::Psram || !harts || !whole).then(|| format!("{asked:?}: {run:?}"))
}

/// The octets of a microsecond, in hundredths, by a counter of 320 a microsecond.
fn a_micro(run: &Copied) -> Option<u64> {
    u64::from(run.octets)
        .checked_mul(32_000)?
        .checked_div(run.cycles)
}

/// What the DMA controller costs the harts, and what they cost it, is a record. That what it
/// wrote is read whole is asked.
fn harts_beside_the_dma(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let harts = [Harts::Rest, Harts::Hart0Walks, Harts::BothWalk];
    let mut alone = [(Other::Rests, Vec::new()), (Other::Walks, Vec::new())];
    let mut rows = harts
        .iter()
        .flat_map(|harts| WAYS.map(|way| (Copy { way, harts: *harts }, Vec::new())))
        .collect::<Vec<_>>();
    // In turn, so that what drifts drifts in all.
    for _ in 0..COPIES {
        for (other, runs) in &mut alone {
            let asked = Walk {
                other: *other,
                reads: COPY_READS,
            };
            runs.push(cx.call(asked, ANSWER)?.hart0);
        }
        for (asked, runs) in &mut rows {
            let run = cx.call(*asked, ANSWER)?;
            if let Some(why) = no_copy(*asked, &run) {
                return Err(Failure::Fail(why));
            }
            runs.push(run);
        }
    }
    for (other, runs) in &alone {
        cx.measure(
            format!("no-copy/{other:?}").to_lowercase(),
            serde_json::json!({
                "hart0_hundredths_a_read": runs.iter().map(|run| a_read(*run)).collect::<Vec<_>>(),
                "hart0_longest_cycles": runs.iter().map(|run| run.longest_cycles).max(),
            }),
        );
    }
    for (asked, runs) in &rows {
        let hart =
            |of: fn(&Copied) -> Option<WalkBy>| runs.iter().filter_map(of).collect::<Vec<_>>();
        let (hart0, hart1) = (hart(|run| run.hart0), hart(|run| run.hart1));
        let reads = |walks: &[WalkBy]| walks.iter().map(|walk| a_read(*walk)).collect::<Vec<_>>();
        cx.measure(
            format!("copy/{:?}/{:?}", asked.way, asked.harts).to_lowercase(),
            serde_json::json!({
                "hundredths_of_octets_a_micro": runs.iter().map(a_micro).collect::<Vec<_>>(),
                "hart0_hundredths_a_read": reads(&hart0),
                "hart0_longest_cycles": hart0.iter().map(|walk| walk.longest_cycles).max(),
                "hart1_hundredths_a_read": reads(&hart1),
                "hart1_longest_cycles": hart1.iter().map(|walk| walk.longest_cycles).max(),
                "stale_words": runs.iter().map(|run| run.stale).collect::<Vec<_>>(),
            }),
        );
    }
    Ok(())
}

/// What the data cache's work over a buffer takes, and what hart 0's loads take meanwhile.
fn the_cache_s_upkeep(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for octets in [64, 1_536, MOST_KEPT] {
        for work in [
            Work::None,
            Work::WriteBackWritten,
            Work::WriteBackClean,
            Work::Drop,
        ] {
            for hart0 in [Other::Rests, Other::Walks] {
                let kept: Kept = cx.call(
                    Upkeep {
                        work,
                        octets,
                        hart0,
                    },
                    ANSWER,
                )?;
                if kept.done != UPKEEPS {
                    return Err(Failure::Fail(format!(
                        "{work:?} over {octets} octets: {kept:?}"
                    )));
                }
                cx.measure(
                    format!("upkeep/{work:?}/{octets}/{hart0:?}").to_lowercase(),
                    serde_json::json!({
                        "least_cycles": kept.least_cycles,
                        "longest_cycles": kept.longest_cycles,
                        "loads": kept.loads.reads,
                        "hundredths_a_load": a_read(kept.loads),
                        "longest_load_cycles": kept.loads.longest_cycles,
                    }),
                );
            }
        }
    }
    Ok(())
}

/// What a text of a datagram costs to copy and to sum, by the form of the loop and by where all of it lies. Told, and
/// judged by nothing but that each copy and each sum was the text's.
fn a_text_copied_and_summed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const ALL: [Form; 11] = [
        Form::Nothing,
        Form::Product,
        Form::Memcpy,
        Form::HalvesBehind,
        Form::Fours,
        Form::FoursOneSum,
        Form::Eights,
        Form::Sixteens,
        Form::EightsWide,
        Form::Copies,
        Form::Sums,
    ];
    let side = |lies, off| Side { lies, off };
    // The network's two ways, and both ends past the cache.
    let sent = (TextLies::Psram, TextLies::Sram);
    let received = (TextLies::Sram, TextLies::Psram);
    let past = (TextLies::Sram, TextLies::Sram);
    let mut asked = Vec::new();
    for form in ALL {
        for (from, to) in [past, sent, received] {
            // As a frame's text and a block's lie: both two octets behind a word.
            for code in [Code::Psram, Code::PsramCold, Code::Sram] {
                asked.push((form, (from, 2), (to, 2), TextLines::Held, code));
            }
            asked.push((form, (from, 2), (to, 2), TextLines::ThrownOut, Code::Psram));
        }
        for (from, to) in [(0, 0), (0, 2), (2, 0)] {
            asked.push((
                form,
                (past.0, from),
                (past.1, to),
                TextLines::Held,
                Code::Psram,
            ));
        }
    }
    for (form, from, to, lines, code) in asked {
        let name = format!(
            "text/{form:?}/{:?}-{}/{:?}-{}/{lines:?}/{code:?}",
            from.0, from.1, to.0, to.1
        )
        .to_lowercase();
        let text = Text {
            form,
            from: side(from.0, from.1),
            to: side(to.0, to.1),
            lines,
            code,
        };
        let of_the_image = matches!(form, Form::Product | Form::Memcpy | Form::HalvesBehind);
        match cx.call(text, ANSWER)? {
            TextRan::Ran(ran) if ran.wrong == 0 => cx.measure(
                name,
                serde_json::json!({
                    "median_cycles": ran.median_cycles,
                    "least_cycles": ran.least_cycles,
                    "longest_cycles": ran.longest_cycles,
                    "instructions": ran.instructions,
                }),
            ),
            TextRan::Refused if of_the_image && code == Code::Sram => {}
            other => return Err(Failure::Fail(format!("{name}: {other:?}"))),
        }
    }
    Ok(())
}

/// Why a pass does not show that the whole memory holds what it is given; none where it
/// does.
fn unwritten(pass: &Wrote) -> Option<String> {
    if pass.hart0.words > 0 || pass.hart1.words > 0 {
        return Some(format!(
            "words were read otherwise than written: {pass:#010x?}"
        ));
    }
    let whole = pass.end.checked_sub(pass.begin) == Some(PSRAM)
        && pass.program > pass.begin
        && pass.program.checked_sub(pass.begin) == Some(pass.own);
    (!whole).then(|| format!("not all of the memory was written: {pass:#010x?}"))
}

/// Why a pass over a memory with one spoilt bit does not show that the passes see one; none
/// where it does.
fn unseen(pass: &Wrote) -> Option<String> {
    let Wrong {
        words,
        at,
        read,
        due,
    } = pass.hart1;
    let seen = pass.hart0.words == 0
        && (words, at, read ^ due) == (1, pass.program, 1)
        // The program is given no copy in a memory that is wrong.
        && pass.own == 0;
    (!seen).then(|| format!("the spoilt word was not seen: {pass:#010x?}"))
}

fn both_harts_write_the_whole_psram(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut pass = |mix, spoil| cx.call(Whole { mix, spoil }, ANSWER);
    let spoilt = pass(0, Spoil::OneWord)?;
    let mut passes = Vec::new();
    for mix in MIXES {
        passes.push(pass(mix, Spoil::Nothing)?);
    }
    cx.measure(
        "whole",
        serde_json::json!({
            "begin": format!("{:#010x}", spoilt.begin),
            "program": format!("{:#010x}", spoilt.program),
            "end": format!("{:#010x}", spoilt.end),
            "own": passes.iter().map(|pass| pass.own).collect::<Vec<_>>(),
            "wrong0": passes.iter().map(|pass| pass.hart0.words).collect::<Vec<_>>(),
            "wrong1": passes.iter().map(|pass| pass.hart1.words).collect::<Vec<_>>(),
            "cycles": passes.iter().map(|pass| pass.cycles).collect::<Vec<_>>(),
        }),
    );
    unseen(&spoilt)
        .or_else(|| passes.iter().find_map(unwritten))
        .map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// Why a run was not as the one before it; none where each was.
fn another(ran: &Ran) -> Option<String> {
    if ran.rounds != RESTARTS || ran.wrong > 0 || ran.set == 0 {
        return Some(format!(
            "{} of {RESTARTS} runs ended, {} answers were not their question's, {} words read",
            ran.rounds, ran.wrong, ran.set
        ));
    }
    (ran.differing > 0).then(|| {
        format!(
            "after {} runs hart 1's own words were not as before the first: {} words, the \
             first at {}, {:#010x} before and {:#010x} after",
            ran.differing, ran.words, ran.at, ran.was, ran.is
        )
    })
}

fn starts_ends_and_starts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ran = cx.call(Runs { rounds: RESTARTS }, ANSWER)?;
    cx.measure(
        "runs",
        serde_json::json!({
            "rounds": ran.rounds,
            "wrong": ran.wrong,
            "set": ran.set,
            "differing": ran.differing,
            "slowest_micros": ran.slowest_micros,
            "took_micros": ran.took_micros,
        }),
    );
    another(&ran).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

fn ends_under_a_looking_hart(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let looked = cx.call(Looks { rounds: LOOKS }, ANSWER)?;
    cx.measure(
        "looks",
        serde_json::json!({
            "rounds": looked.rounds,
            "looks": looked.looks,
            "slowest_micros": looked.slowest_micros,
            "took_micros": looked.took_micros,
        }),
    );
    if looked.rounds == LOOKS && micros(looked.slowest_micros) < LOST {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "{} of {LOOKS} runs ended, the longest after {} us",
            looked.rounds, looked.slowest_micros
        )))
    }
}

fn a_line_without_a_handler(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (number, hart) in [Which::Hart0, Which::Hart1].into_iter().enumerate() {
        cx.raises_unserved(number, STRAY_LINE)?;
        // Twice: the hart that went on is entered again.
        for _ in 0..2 {
            let strayed = cx.call(Stray { hart }, ANSWER)?;
            cx.measure(
                format!("stray-{hart:?}").to_lowercase(),
                serde_json::json!({
                    "closed": strayed.closed,
                    "line": strayed.line,
                    "others": strayed.others,
                }),
            );
            let expected = Strayed {
                closed: OPENED,
                line: Some(STRAY_LINE),
                others: 0,
            };
            if strayed != expected {
                return Err(Failure::Fail(format!(
                    "{hart:?}: expected {expected:?}, read {strayed:?}"
                )));
            }
        }
    }
    Ok(())
}

/// What one time left: the hart whose whole record the next start was told, and the causes
/// that the two harts read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Left {
    recorded: u8,
    causes: [u8; 2],
}

/// What a start was told of a time; none where it is no hart's illegal instruction.
fn left(told: &BootEvidence) -> Option<Left> {
    match &told.end {
        End::Exception(fault)
            if TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction =>
        {
            Some(Left {
                recorded: fault.trap.hart,
                causes: [told.raw_reset_reason, told.raw_reset_reason_hart1],
            })
        }
        _ => None,
    }
}

/// Whether the hart that recorded is one that reset the chip: its own cause says it. Else the
/// second hart reset the chip under the first one's record.
fn one_hart_s(left: Left) -> bool {
    left.causes.get(usize::from(left.recorded)) == Some(&RESET_THE_CHIP)
}

/// The ends of [`Crash::PanicBesideATrap`]: hart 0's panic or hart 1's exception, whole, with the
/// causes that the harts read; none where it is another.
fn left_beside(told: &BootEvidence) -> Option<Left> {
    let recorded = match &told.end {
        End::Panic(panic)
            if panic.hart == 0 && !panic.in_interrupt && panic.file.ends_with(PANICS_IN) =>
        {
            0
        }
        End::Exception(fault)
            if fault.trap.hart == 1
                && TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction =>
        {
            1
        }
        _ => return None,
    };
    Some(Left {
        recorded,
        causes: [told.raw_reset_reason, told.raw_reset_reason_hart1],
    })
}

/// How far ahead the next panic is asked: nearer to where either may come first.
fn ahead(last: i32, left: Left) -> i32 {
    let next = if left.recorded == 0 {
        last.saturating_sub(AHEAD_STEP)
    } else {
        last.saturating_add(AHEAD_STEP)
    };
    next.clamp(-MOST_APART_MICROS, MOST_APART_MICROS)
}

/// Why the times do not show that one hart records and resets; none where they do.
fn torn(times: &[Left]) -> Result<(), Failure> {
    if let Some(at) = times.iter().position(|&left| !one_hart_s(left)) {
        return Err(Failure::Fail(format!(
            "time {at}: the record is one hart's and the reset another's: {:x?}",
            times.get(at)
        )));
    }
    // Nothing refutes the case then: it was not asked.
    never_first(times).map_or(Ok(()), |hart| {
        Err(Failure::NotJudged(
            Cause::Evidence,
            format!("hart {hart} came first in none of {} times", times.len()),
        ))
    })
}

/// A hart that came first in none of `times`.
fn never_first(times: &[Left]) -> Option<u8> {
    [0, 1]
        .into_iter()
        .find(|hart| times.iter().all(|left| left.recorded != *hart))
}

fn both_harts_trap(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut times = Vec::new();
    let mut other = None;
    while times.len() < TRAPS || (never_first(&times).is_some() && times.len() < MOST_TRAPS) {
        cx.call(TrapBoth, ANSWER)?;
        cx.follow_restart()?;
        let told = cx.call(GetBootStatus, ANSWER)?;
        let Some(left) = left(&told) else {
            other = Some(told);
            break;
        };
        times.push(left);
    }
    cx.measure(
        "recorded",
        times
            .iter()
            .map(|left| serde_json::json!({ "hart": left.recorded, "causes": left.causes }))
            .collect::<serde_json::Value>(),
    );
    if let Some(told) = other {
        return Err(Failure::Fail(format!(
            "time {}: expected one hart's trap, read the causes {:#04x} and {:#04x} and {:?}",
            times.len(),
            told.raw_reset_reason,
            told.raw_reset_reason_hart1,
            told.end
        )));
    }
    torn(&times)
}

fn a_panic_beside_a_trap(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (mut times, mut asked) = (Vec::new(), Vec::new());
    let (mut ahead_micros, mut other) = (0, None);
    while times.len() < TRAPS || (never_first(&times).is_some() && times.len() < MOST_TRAPS) {
        cx.call(Crash::PanicBesideATrap { ahead_micros }, ANSWER)?;
        cx.follow_restart()?;
        let told = cx.call(GetBootStatus, ANSWER)?;
        let Some(left) = left_beside(&told) else {
            other = Some(told);
            break;
        };
        times.push(left);
        asked.push(ahead_micros);
        ahead_micros = ahead(ahead_micros, left);
    }
    cx.measure(
        "recorded",
        times
            .iter()
            .zip(&asked)
            .map(|(left, ahead)| {
                serde_json::json!({
                    "hart": left.recorded, "causes": left.causes, "ahead_micros": ahead
                })
            })
            .collect::<serde_json::Value>(),
    );
    if let Some(told) = other {
        return Err(Failure::Fail(format!(
            "time {}: expected hart 0's panic or hart 1's trap, read the causes {:#04x} and \
             {:#04x} and {:?}",
            times.len(),
            told.raw_reset_reason,
            told.raw_reset_reason_hart1,
            told.end
        )));
    }
    torn(&times)
}

/// What hart 1 does as hart 0 traps, and what the fatal path is answered that would stop it.
const BESIDE: [(Peer, Stop); 3] = [
    (Peer::Computes, Stop::Taken),
    (Peer::Rests, Stop::Taken),
    (Peer::Computes, Stop::Refused),
];

/// What the start behind a trap of hart 0 beside hart 1 was told is not as `stop` has it; none
/// where it is. A hart that waits for an interrupt does not confirm its stop.
fn unlike_a_stop(told: &BootEvidence, peer: Peer, stop: Stop) -> Option<String> {
    let confirmed = stop == Stop::Taken && peer == Peer::Computes;
    let lawful = matches!(
        &told.end,
        End::Exception(fault)
            if fault.trap.hart == 0
                && TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction
                && fault.observed.as_ref().is_some_and(|read| read.stop_confirmed == confirmed)
    ) && told.raw_reset_reason == RESET_THE_CHIP;
    (!lawful).then(|| {
        format!(
            "{peer:?}, {stop:?}: expected hart 0's illegal instruction, hart 1's stop confirmed: \
             {confirmed}, and the cause {RESET_THE_CHIP:#04x}; read {:#04x} and {:?}",
            told.raw_reset_reason, told.end
        )
    })
}

fn a_stop_that_is_refused(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut differ = Vec::new();
    for (peer, stop) in BESIDE {
        cx.call(Crash::TrapBeside { peer, stop }, ANSWER)?;
        let ordered = Instant::now();
        cx.follow_restart()?;
        let after = ordered.elapsed();
        let told = cx.call(GetBootStatus, ANSWER)?;
        cx.measure(
            format!("told-{peer:?}-{stop:?}").to_lowercase(),
            serde_json::json!({
                "causes": [told.raw_reset_reason, told.raw_reset_reason_hart1],
                "stood": format!("{:x?}", told.stood),
                "end": format!("{:x?}", told.end),
                "after_ms": after.as_millis(),
            }),
        );
        differ.extend(unlike_a_stop(&told, peer, stop));
        if after > AT_ONCE {
            differ.push(format!(
                "{peer:?}, {stop:?}: the next start answered after {after:?}"
            ));
        }
    }
    all_as_expected(&differ)
}

fn a_resting_hart_is_stalled(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut differ = Vec::new();
    for door in DOORS {
        let way = Held::StalledAtRest;
        cx.call(Hold { way, door }, ANSWER)?;
        cx.follow_restart()?;
        let told = cx.call(GetBootStatus, ANSWER)?;
        cx.measure(
            format!("rest/{door:?}").to_lowercase(),
            serde_json::json!({
                "stood": format!("{:x?}", told.stood),
                "end": format!("{:x?}", told.end),
            }),
        );
        let as_expected = matches!(
            &told.end,
            End::Program { reason } if reason.as_str() == REST_STALLED_WHEN_RUNG
        );
        if !as_expected {
            differ.push(format!(
                "{door:?}: expected {REST_STALLED_WHEN_RUNG}, read {:?}",
                told.end
            ));
        }
    }
    all_as_expected(&differ)
}

/// A case whose every step was measured before any was judged.
fn all_as_expected(differ: &[String]) -> Result<(), Failure> {
    if differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(differ.join("; ")))
    }
}

const fn number(hart: Which) -> u8 {
    match hart {
        Which::Hart0 => 0,
        Which::Hart1 => 1,
    }
}

/// The interrupt level that a trap interrupted, as the hart has it.
fn interrupted(mcause: u32) -> Option<u8> {
    let mcause = usize::try_from(mcause).ok()?;
    Some(clic::mpil(mcause).byte())
}

/// What the start behind a trap in `hart`'s nested interrupts was told is not as it is; none where
/// it is: the last interrupt interrupted the lower handler, and the stack is the interrupts'.
fn unlike_nested(told: &BootEvidence, hart: Which) -> Option<String> {
    let lawful = matches!(
        &told.end,
        End::Exception(fault)
            if fault.trap.hart == number(hart)
                && TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction
                && interrupted(fault.trap.mcause) == Some(LOWER_LEVEL)
                && fault.trap.sp != fault.trap.mscratch
                && fault.observed.is_some()
    ) && [told.raw_reset_reason, told.raw_reset_reason_hart1]
        .get(usize::from(number(hart)))
        == Some(&RESET_THE_CHIP);
    (!lawful).then(|| {
        format!(
            "{hart:?}: expected its illegal instruction above the level {LOWER_LEVEL:#04x} on the \
             interrupts' stack; read {:x?}",
            told.end
        )
    })
}

/// Why `chain` does not lead through both handlers to the interrupts' entry; none where it does.
fn unlike_through_both(chain: Option<&CrashChain>, hart: Which) -> Option<String> {
    let through = chain.is_some_and(|chain| {
        let mut at = chain.lines.iter();
        chain.whole
            && NESTED_IN
                .iter()
                .all(|name| at.any(|line| line.contains(name)))
    });
    (!through)
        .then(|| format!("{hart:?}: expected a whole chain through {NESTED_IN:?}, read {chain:?}"))
}

fn a_trap_in_nested_interrupts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut differ = Vec::new();
    for hart in [Which::Hart0, Which::Hart1] {
        let then = Then::Ends;
        cx.call(Crash::TrapInNestedInterrupts { hart, then }, ANSWER)?;
        cx.follow_restart()?;
        let told = cx.call(GetBootStatus, ANSWER)?;
        let chain = cx.crash_chain(ANSWER)?;
        cx.measure(
            format!("told-{hart:?}").to_lowercase(),
            serde_json::json!({
                "causes": [told.raw_reset_reason, told.raw_reset_reason_hart1],
                "end": format!("{:x?}", told.end),
                "chain": chain.as_ref().map(|chain| &chain.lines),
            }),
        );
        differ.extend(unlike_nested(&told, hart));
        differ.extend(unlike_through_both(chain.as_ref(), hart));
    }
    all_as_expected(&differ)
}

fn nested_interrupts_that_lock(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut differ = Vec::new();
    for hart in [Which::Hart0, Which::Hart1] {
        let then = Then::TrapsAgain;
        let name = format!("told-{hart:?}").to_lowercase();
        let (told, after) = locked_by(cx, &name, |cx| {
            cx.call(Crash::TrapInNestedInterrupts { hart, then }, ANSWER)
                .map(|_| ())
        })?;
        match hart {
            Which::Hart0 => {
                differ.extend(unlike_a_lock_up_of_hart_0(&told));
                if !FIRST_STAGE.contains(&after) {
                    differ.push(format!(
                        "the next start answered after {after:?}, expected within {FIRST_STAGE:?}"
                    ));
                }
            }
            Which::Hart1 => {
                differ.extend(unlike_a_lock_up(&told, 1));
                differ.extend(unlike_both_stages(after));
            }
        }
    }
    all_as_expected(&differ)
}

/// Why the start after a lock-up of hart 0, which had asked for hart 1's stall, was not told what
/// it is; none where it was. Hart 0 itself is not stalled, so the narrow reset has it go on, and the
/// chip's record of the lock-up is kept.
fn unlike_a_lock_up_of_hart_0(told: &BootEvidence) -> Option<String> {
    let lawful = matches!(
        &told.end,
        End::Exception(fault)
            if fault.trap.hart == 0
                && TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction
                && fault.observed.is_none()
    ) && told.raw_reset_reason == WATCHDOG_OF_THE_SYSTEM
        && matches!(told.stood, [Stood::Locked { .. }, _]);
    (!lawful).then(|| {
        format!(
            "expected hart 0's illegal instruction and its lock-up, and the cause \
             {WATCHDOG_OF_THE_SYSTEM:#04x}; read {:#04x}, {:x?} and {:?}",
            told.raw_reset_reason, told.stood, told.end
        )
    })
}

/// Why the start after a lock-up of `hart`, which had stopped the other, was not told what it
/// is; none where it was. The wide reset leaves the program's record alone: the chip's of the
/// lock-up is gone, and so is where the harts stood.
fn unlike_a_lock_up(told: &BootEvidence, hart: u8) -> Option<String> {
    let trapped = matches!(
        &told.end,
        End::Exception(fault)
            if fault.trap.hart == hart
                && TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction
                && fault.observed.is_none()
    );
    let lawful =
        trapped && told.raw_reset_reason == WATCHDOG_OF_ALL && told.stood == [Stood::Untold; 2];
    (!lawful).then(|| {
        format!(
            "expected hart {hart}'s illegal instruction and the cause {WATCHDOG_OF_ALL:#04x}, and \
             no word of where a hart stood; read {:#04x}, {:x?} and {:?}",
            told.raw_reset_reason, told.stood, told.end
        )
    })
}

/// Have a hart lock by `order`; what the start behind it was told, and how long after the order.
fn locked_by(
    cx: &mut Cx<'_>,
    name: &str,
    order: impl FnOnce(&mut Cx<'_>) -> Result<(), Failure>,
) -> Result<(BootEvidence, Duration), Failure> {
    // From the host's reset on the watchdog has both its stages, whatever case came before.
    cx.reset()?;
    order(cx)?;
    let ordered = Instant::now();
    cx.leaves_its_boot(BOTH_STAGES.end().saturating_add(ANSWER))?;
    cx.follow_restart()?;
    let after = ordered.elapsed();
    let told = cx.call(GetBootStatus, ANSWER)?;
    cx.measure(
        name,
        serde_json::json!({
            "causes": [told.raw_reset_reason, told.raw_reset_reason_hart1],
            "stood": format!("{:x?}", told.stood),
            "end": format!("{:?}", told.end),
            "after_ms": after.as_millis(),
        }),
    );
    Ok((told, after))
}

/// Why the next start was too early or too late for the watchdog's second stage; none where it
/// was neither.
fn unlike_both_stages(after: Duration) -> Option<String> {
    (!BOTH_STAGES.contains(&after)).then(|| {
        format!("the next start answered after {after:?}, expected within {BOTH_STAGES:?}")
    })
}

fn hart_1_stops_hart_0_and_locks(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (told, after) = locked_by(cx, "told", |cx| cx.call(Lock, ANSWER).map(|_| ()))?;
    let differ: Vec<_> = unlike_a_lock_up(&told, 1)
        .into_iter()
        .chain(unlike_both_stages(after))
        .collect();
    all_as_expected(&differ)
}

fn a_hart_that_hangs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(Hang, ANSWER)?;
    cx.follow_restart()?;
    let told = cx.call(GetBootStatus, ANSWER)?;
    cx.measure(
        "told",
        serde_json::json!({
            "cause": told.raw_reset_reason,
            "stood": format!("{:x?}", told.stood),
            "end": format!("{:?}", told.end),
        }),
    );
    match (&told.end, told.stood) {
        (End::Program { reason }, [Stood::At(_), Stood::At(_)])
            if reason.as_str() == SILENT && told.reset_reason == ResetReason::Software =>
        {
            Ok(())
        }
        (end, stood) => Err(Failure::Fail(format!(
            "expected the program's end by {SILENT} and where each hart stood, read {:?}, \
             {stood:x?} and {end:?}",
            told.reset_reason
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mcause` of an illegal instruction.
    const ILLEGAL: u32 = 2;
    use oer_hil_services_hart_1::{Half, Look};
    use oer_protocols_hil_protocol::{
        ExceptionFault, LockupException, PlatformPanic, TRAP_SOURCE_WORDS, TrapObservation,
        TrapState,
    };

    const RUN: Crossed = Crossed {
        to_hart0: 2 * ROUNDS,
        to_hart1: 2 * ROUNDS,
        wrong: 0,
        slowest0_micros: 40,
        slowest1_micros: 30,
        took_micros: 1_000,
    };

    #[test]
    fn the_runs_pass_only_where_the_wakes_crossed_and_none_was_late() {
        let runs = |last: Crossed| {
            let mut runs = [RUN; RUNS as usize];
            runs[3] = last;
            doubt(&sum(&runs))
        };
        assert_eq!(runs(RUN), None);
        for late in [
            Crossed {
                slowest0_micros: 5_000,
                ..RUN
            },
            Crossed {
                slowest1_micros: 5_000,
                ..RUN
            },
        ] {
            assert!(runs(late).unwrap().contains("a lost wake"));
        }
        assert!(
            runs(Crossed { wrong: 1, ..RUN })
                .unwrap()
                .contains("not their question's")
        );
        let few = [Crossed { to_hart1: 1, ..RUN }; RUNS as usize];
        assert!(doubt(&sum(&few)).unwrap().contains("too few"));
    }

    #[test]
    fn a_record_of_one_hart_beside_the_other_s_reset_fails() {
        let left = |recorded, causes| Left { recorded, causes };
        let lawful = [
            left(0, [0x03, 0x0c]),
            left(0, [0x03, 0x03]),
            left(1, [0x0c, 0x03]),
            left(1, [0x03, 0x03]),
        ];
        assert!(torn(&lawful).is_ok());
        for other in [
            // The second hart reset the chip under the first one's record, either way.
            left(0, [0x0c, 0x03]),
            left(1, [0x03, 0x0c]),
            // A watchdog's reset, a lock-up, and a hart the chip has not.
            left(0, [0x10, 0x10]),
            left(1, [0x10, 0x10]),
            left(1, [0x03, 0x1a]),
            left(2, [0x03, 0x03]),
        ] {
            let times = [lawful[0], lawful[2], other];
            let Err(Failure::Fail(why)) = torn(&times) else {
                panic!("{other:x?} passes");
            };
            assert!(why.contains("time 2"), "{why}");
        }
        // A hart that never came first was not asked: no verdict.
        for (one, never) in [(lawful[0], "hart 1"), (lawful[2], "hart 0")] {
            let Err(Failure::NotJudged(Cause::Evidence, why)) = torn(&[one; 3]) else {
                panic!("no verdict");
            };
            assert!(why.contains(never), "{why}");
        }
    }

    const UNTOLD: [Stood; 2] = [Stood::Untold; 2];

    /// What a start is told behind an exception of `hart`: `observed` is whether the other
    /// confirmed its stop, where that was read.
    fn trapped(hart: u8, cause: u8, observed: Option<bool>) -> BootEvidence {
        BootEvidence {
            reset_reason: ResetReason::Other,
            raw_reset_reason: cause,
            raw_reset_reason_hart1: cause,
            stood: UNTOLD,
            end: End::Exception(ExceptionFault {
                trap: TrapState {
                    hart,
                    mcause: u32::from(LOWER_LEVEL) << 16 | ILLEGAL,
                    mepc: 0,
                    mtval: 0,
                    ra: 0,
                    sp: 0x100,
                    mscratch: 0x200,
                    failed_access: None,
                },
                observed: observed.map(|stop_confirmed| TrapObservation {
                    stop_confirmed,
                    mtvec: 0,
                    mtvt: 0,
                    pending: [0; TRAP_SOURCE_WORDS],
                }),
            }),
            starts: 2,
        }
    }

    fn panicked(hart: u8, file: &str) -> BootEvidence {
        BootEvidence {
            end: End::Panic(PlatformPanic {
                hart,
                in_interrupt: false,
                interrupted_pc: None,
                file: file.parse().expect("it fits"),
                line: 1,
                column: 1,
            }),
            ..trapped(0, RESET_THE_CHIP, None)
        }
    }

    #[test]
    fn a_lock_up_passes_by_its_record_the_wide_reset_and_no_place_alone() {
        for hart in [0, 1] {
            let locked = trapped(hart, WATCHDOG_OF_ALL, None);
            assert_eq!(unlike_a_lock_up(&locked, hart), None);
            for other in [
                trapped(1 - hart, WATCHDOG_OF_ALL, None),
                // The narrow reset, which leaves the other hart stopped, or did so until now.
                trapped(hart, 0x09, None),
                // The handler came through its reading: nothing trapped in it.
                trapped(hart, WATCHDOG_OF_ALL, Some(true)),
                BootEvidence {
                    stood: [Stood::At(4), Stood::Untold],
                    ..trapped(hart, WATCHDOG_OF_ALL, None)
                },
            ] {
                assert!(unlike_a_lock_up(&other, hart).is_some(), "{other:?} passes");
            }
        }
    }

    #[test]
    fn a_lock_up_of_hart_0_passes_by_its_record_and_the_chip_s() {
        let exception = LockupException {
            cause: ILLEGAL,
            mtval: 0,
            mepc: 4,
        };
        let locked = BootEvidence {
            stood: [
                Stood::Locked {
                    first: exception,
                    later: exception,
                },
                Stood::At(4),
            ],
            ..trapped(0, WATCHDOG_OF_THE_SYSTEM, None)
        };
        assert_eq!(unlike_a_lock_up_of_hart_0(&locked), None);
        for other in [
            trapped(0, WATCHDOG_OF_THE_SYSTEM, None),
            BootEvidence {
                raw_reset_reason: WATCHDOG_OF_ALL,
                ..locked.clone()
            },
            BootEvidence {
                end: trapped(1, 0, None).end,
                ..locked.clone()
            },
        ] {
            assert!(
                unlike_a_lock_up_of_hart_0(&other).is_some(),
                "{other:?} passes"
            );
        }
    }

    #[test]
    fn a_panic_of_hart_0_or_a_trap_of_hart_1_is_the_end_of_both_at_once() {
        let file = format!("probes/esp32s31-{PANICS_IN}");
        let recorded = |told: &BootEvidence| left_beside(told).map(|left| left.recorded);
        assert_eq!(recorded(&panicked(0, &file)), Some(0));
        assert_eq!(recorded(&trapped(1, RESET_THE_CHIP, Some(true))), Some(1));
        for other in [
            panicked(1, &file),
            panicked(0, "src/other.rs"),
            trapped(0, RESET_THE_CHIP, Some(true)),
            BootEvidence {
                end: End::Unrecorded,
                ..panicked(0, &file)
            },
        ] {
            assert_eq!(recorded(&other), None, "{other:?}");
        }
    }

    #[test]
    fn the_next_panic_is_asked_nearer_to_where_either_comes_first() {
        let left = |recorded| Left {
            recorded,
            causes: [RESET_THE_CHIP; 2],
        };
        assert_eq!(ahead(0, left(0)), -AHEAD_STEP);
        assert_eq!(ahead(0, left(1)), AHEAD_STEP);
        assert_eq!(ahead(AHEAD_STEP, left(0)), 0);
        assert_eq!(ahead(MOST_APART_MICROS, left(1)), MOST_APART_MICROS);
        assert_eq!(ahead(-MOST_APART_MICROS, left(0)), -MOST_APART_MICROS);
    }

    #[test]
    fn a_stop_is_told_as_it_was_answered() {
        for ((peer, stop), confirmed) in BESIDE.into_iter().zip([true, false, false]) {
            let told = |confirmed| trapped(0, RESET_THE_CHIP, confirmed);
            assert_eq!(unlike_a_stop(&told(Some(confirmed)), peer, stop), None);
            for other in [
                told(Some(!confirmed)),
                told(None),
                trapped(1, RESET_THE_CHIP, Some(confirmed)),
                trapped(0, WATCHDOG_OF_ALL, Some(confirmed)),
            ] {
                assert!(
                    unlike_a_stop(&other, peer, stop).is_some(),
                    "{other:?} passes"
                );
            }
        }
    }

    #[test]
    fn a_trap_in_nested_interrupts_is_told_by_its_level_and_its_stack() {
        let told = trapped(1, RESET_THE_CHIP, Some(true));
        assert_eq!(unlike_nested(&told, Which::Hart1), None);
        assert!(unlike_nested(&told, Which::Hart0).is_some());
        let with = |change: fn(&mut TrapState)| {
            let mut told = told.clone();
            if let End::Exception(fault) = &mut told.end {
                change(&mut fault.trap);
            }
            unlike_nested(&told, Which::Hart1)
        };
        // An interrupt of the task, and the task's stack.
        assert!(with(|trap| trap.mcause = ILLEGAL).is_some());
        assert!(with(|trap| trap.sp = trap.mscratch).is_some());
    }

    #[test]
    fn a_chain_leads_through_both_handlers_in_their_order_to_the_entry() {
        let [inner, outer] = NESTED_IN;
        let chain = |whole, lines: &[&str]| CrashChain {
            whole,
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
        };
        let unlike = |chain: CrashChain| unlike_through_both(Some(&chain), Which::Hart0);
        assert_eq!(unlike(chain(true, &[inner, "between", outer, "end"])), None);
        assert!(unlike(chain(false, &[inner, outer])).is_some());
        assert!(unlike(chain(true, &[outer, inner])).is_some());
        assert!(unlike(chain(true, &[inner])).is_some());
        assert!(unlike_through_both(None, Which::Hart0).is_some());
    }

    #[test]
    fn a_clock_is_one_only_where_no_reading_is_out_of_its_place() {
        let read = ReadBy {
            reads: READS,
            unverified: 3,
            back: 0,
            behind: 0,
            ahead: 0,
            longest_cycles: 900,
        };
        let run = |hart1| Clocked { hart0: read, hart1 };
        assert_eq!(two_times(&[run(read)]), None);
        for wrong in [
            ReadBy { back: 1, ..read },
            ReadBy { behind: 1, ..read },
            ReadBy { ahead: 1, ..read },
            ReadBy {
                reads: READS / 2 - 1,
                ..read
            },
        ] {
            assert!(two_times(&[run(read), run(wrong)]).is_some(), "{wrong:?}");
        }
    }

    #[test]
    fn a_copy_counts_where_it_outlasts_the_walk_and_its_data_are_whole() {
        let walk = |cycles| {
            Some(WalkBy {
                reads: COPY_READS,
                longest_cycles: 200,
                cycles,
            })
        };
        let good = Copied {
            hart0: walk(1_000),
            hart1: walk(1_000),
            octets: 4_032,
            cycles: 1_000,
            outlasted: true,
            end: CopyEnd::Whole,
            stale: 0,
            wrong: 0,
            beside: 0,
            lies: Lies::Psram,
        };
        let asked = |way, harts| Copy { way, harts };
        let both = asked(Way::SramToPsram, Harts::BothWalk);
        assert_eq!(no_copy(both, &good), None);
        for bad in [
            Copied {
                hart1: walk(999),
                ..good
            },
            Copied {
                outlasted: false,
                ..good
            },
            Copied {
                end: CopyEnd::Faulted,
                ..good
            },
            Copied { wrong: 1, ..good },
            Copied { beside: 1, ..good },
            Copied { octets: 0, ..good },
            Copied {
                lies: Lies::Elsewhere,
                ..good
            },
        ] {
            assert!(no_copy(both, &bad).is_some(), "{bad:?}");
        }
        // With the harts at rest the old words are the control of the drop.
        let rest = |stale| Copied {
            hart0: None,
            hart1: None,
            stale,
            ..good
        };
        let to = |way| asked(way, Harts::Rest);
        assert_eq!(no_copy(to(Way::WithinPsram), &rest(1)), None);
        assert!(no_copy(to(Way::WithinPsram), &rest(0)).is_some());
        assert_eq!(no_copy(to(Way::PsramToSram), &rest(0)), None);
        assert_eq!(a_micro(&rest(0)), Some(129_024));
    }

    #[test]
    fn waits_pass_only_whole_and_none_before_its_instant_or_long_after() {
        let by = WaitsBy {
            waits: 8 * WAIT_ROUNDS,
            early: 0,
            late: 0,
            latest_micros: 60,
        };
        let run = |hart1| Waited { hart0: by, hart1 };
        assert_eq!(a_wait_astray(Together::Eight, &run(by)), None);
        assert!(a_wait_astray(Together::One, &run(by)).is_some());
        for wrong in [
            WaitsBy { early: 1, ..by },
            WaitsBy { late: 1, ..by },
            WaitsBy { waits: 7, ..by },
        ] {
            let why = a_wait_astray(Together::Eight, &run(wrong)).expect("it fails");
            assert!(why.contains("hart 1"), "{why}");
        }
    }

    #[test]
    fn a_walk_counts_only_beside_the_other_hart_s_whole_one() {
        let walk = |cycles| WalkBy {
            reads: MOST_READS,
            longest_cycles: 500,
            cycles,
        };
        let run = |hart1, lies| Walked {
            hart0: walk(1_000),
            hart1,
            lies,
        };
        assert_eq!(no_walk(Other::Rests, &run(None, Lies::Psram)), None);
        let whole = run(Some(walk(1_000)), Lies::Psram);
        assert_eq!(no_walk(Other::Walks, &whole), None);
        assert!(no_walk(Other::Rests, &whole).is_some());
        for wrong in [
            run(None, Lies::Psram),
            run(Some(walk(999)), Lies::Psram),
            run(Some(walk(1_000)), Lies::Elsewhere),
        ] {
            assert!(no_walk(Other::Walks, &wrong).is_some(), "{wrong:?}");
        }
    }

    #[test]
    fn a_run_is_as_the_first_only_with_every_word_as_it_was() {
        let ran = Ran {
            rounds: RESTARTS,
            wrong: 0,
            set: 100,
            differing: 0,
            words: 0,
            at: 0,
            was: 0,
            is: 0,
            slowest_micros: 1_500,
            took_micros: 150_000,
        };
        assert_eq!(another(&ran), None);
        for other in [
            Ran {
                rounds: RESTARTS - 1,
                ..ran
            },
            Ran { wrong: 1, ..ran },
            Ran {
                differing: 1,
                ..ran
            },
        ] {
            assert!(another(&other).is_some());
        }
    }

    /// 320 cycles a microsecond.
    const WALK: Missed = Missed {
        reads: MOST_READS,
        longest_cycles: 640,
        cycles: 32_000_000,
        took_micros: 100_000,
        polled_cycles: 32_400_000,
        polled: 0x5000_0010,
        walked: 0x5000_0040,
        lies: Lies::Psram,
    };

    fn sixteen(last: Missed) -> Walks {
        let mut runs = vec![WALK; WALKS];
        runs[3] = last;
        Walks {
            runs,
            restarted: false,
        }
    }

    #[test]
    fn reads_pass_only_whole_in_time_and_beside_a_hart_that_polls() {
        assert_eq!(sixteen(WALK).doubt(), None);
        let late = Missed {
            longest_cycles: 6_400,
            ..WALK
        };
        assert_eq!(longest(&late), Some(STARVED));
        assert!(sixteen(late).doubt().unwrap().contains("kept waiting"));
        for short in [
            Missed {
                polled_cycles: 1,
                ..WALK
            },
            Missed { reads: 1, ..WALK },
        ] {
            assert!(sixteen(short).doubt().unwrap().contains("short"));
        }
        // The SRAM asks nothing of the cache, whatever the figures are.
        let elsewhere = Missed {
            lies: Lies::Elsewhere,
            ..WALK
        };
        assert!(sixteen(elsewhere).doubt().unwrap().contains("PSRAM"));
        let restarted = Walks {
            restarted: true,
            ..sixteen(WALK)
        };
        assert!(restarted.doubt().is_some());
    }

    const RIGHT: Wrong = Wrong {
        words: 0,
        at: 0,
        read: 0,
        due: 0,
    };
    const PASS: Wrote = Wrote {
        begin: 0x5000_0000,
        program: 0x5004_7000,
        end: 0x5100_0000,
        own: 0x4_7000,
        hart0: RIGHT,
        hart1: RIGHT,
        cycles: 1,
    };

    #[test]
    fn a_pass_is_whole_with_the_programs_own_place_and_without_a_wrong_word() {
        assert_eq!(unwritten(&PASS), None);
        let wrong = Wrong { words: 1, ..RIGHT };
        for pass in [
            Wrote {
                hart0: wrong,
                ..PASS
            },
            Wrote {
                hart1: wrong,
                ..PASS
            },
            // The program's place left out, or in part.
            Wrote { own: 0, ..PASS },
            Wrote {
                own: 0x4_6000,
                ..PASS
            },
            // No places at all, and half a memory.
            Wrote {
                begin: 0,
                program: 0,
                end: 0,
                own: 0,
                ..PASS
            },
            Wrote {
                end: 0x5080_0000,
                ..PASS
            },
        ] {
            assert!(unwritten(&pass).is_some(), "{pass:?}");
        }
    }

    #[test]
    fn a_spoilt_bit_is_seen_by_the_hart_that_reads_it_and_nothing_else_is() {
        let seen = Wrote {
            own: 0,
            hart1: Wrong {
                words: 1,
                at: PASS.program,
                read: 6,
                due: 7,
            },
            ..PASS
        };
        assert_eq!(unseen(&seen), None);
        assert!(unseen(&PASS).is_some());
        assert!(
            unseen(&Wrote {
                own: PASS.own,
                ..seen
            })
            .is_some()
        );
        assert!(
            unseen(&Wrote {
                hart0: seen.hart1,
                ..seen
            })
            .is_some()
        );
        let two = Wrong {
            words: 2,
            ..seen.hart1
        };
        assert!(unseen(&Wrote { hart1: two, ..seen }).is_some());
    }

    const ASKED: Ring = Ring {
        target: Which::Hart1,
        door: Door::Pend,
        state: State::Rests,
        rounds: 10,
    };
    const RUNG: Rung = Rung {
        rings: 10,
        entries: 10,
        silent: 0,
        early: 0,
        unseen: 0,
        differing: 0,
        stopped: false,
        store: Span::NONE,
        read: Span::NONE,
        entered: Span::NONE,
    };

    #[test]
    fn a_ring_is_one_entry_and_moves_no_other_line() {
        assert_eq!(a_wrong_ring(ASKED, &RUNG), None);
        for rung in [
            Rung { entries: 9, ..RUNG },
            Rung {
                entries: 11,
                ..RUNG
            },
            Rung { silent: 1, ..RUNG },
            Rung { early: 1, ..RUNG },
            Rung { unseen: 1, ..RUNG },
            Rung {
                differing: 1,
                ..RUNG
            },
            Rung {
                stopped: true,
                ..RUNG
            },
        ] {
            assert!(a_wrong_ring(ASKED, &rung).is_some(), "{rung:?}");
        }
        // Rung twice a round, the hart enters twice.
        let inside = Ring {
            state: State::Inside,
            ..ASKED
        };
        assert!(a_wrong_ring(inside, &RUNG).is_some());
        let twice = Rung {
            rings: 20,
            entries: 20,
            ..RUNG
        };
        assert_eq!(a_wrong_ring(inside, &twice), None);
    }

    #[test]
    fn a_run_of_both_harts_loses_no_ring_and_no_pend_of_its_own() {
        const HALF: Half = Half {
            rings: 150_000,
            lost: 0,
            found: 0,
            pends: BOTH_ROUNDS,
            beside: BOTH_ROUNDS,
            differing: 0,
            entries: 140_000,
            slowest: 900,
            waits: [0; 8],
            own_waits: [0; 8],
            long: 0,
            pending: 0,
            moved: 0,
        };
        let of = |hart1| a_lost_ring(Door::Msip, &RungBoth { hart0: HALF, hart1 });
        assert_eq!(of(HALF), None);
        for half in [
            Half { lost: 1, ..HALF },
            Half {
                beside: BOTH_ROUNDS - 1,
                ..HALF
            },
            Half {
                differing: 1,
                ..HALF
            },
        ] {
            assert!(of(half).is_some(), "{half:?}");
        }
    }

    #[test]
    fn the_words_are_the_manuals_where_a_store_moves_the_other_hart_alone() {
        const CLOSED: u32 = 0x3f01_0000;
        const BEFORE: Look = Look {
            answered: true,
            own: 0,
            other: 0,
            theirs: 0,
            line: CLOSED,
            own_line: CLOSED,
            unlike: 0,
        };
        const RAISED: Look = Look {
            other: 1,
            theirs: 1,
            line: CLOSED | PENDS,
            ..BEFORE
        };
        const TOLD: Windowed = Windowed {
            before: BEFORE,
            raised: RAISED,
            lowered: BEFORE,
            after_first: 40,
            after_last: -40,
        };
        assert_eq!(other_words(&TOLD), None);
        for told in [
            Windowed {
                raised: Look { own: 1, ..RAISED },
                ..TOLD
            },
            Windowed {
                raised: BEFORE,
                ..TOLD
            },
            Windowed {
                lowered: RAISED,
                ..TOLD
            },
            Windowed {
                before: Look {
                    unlike: 1,
                    ..BEFORE
                },
                ..TOLD
            },
            Windowed {
                before: Look {
                    answered: false,
                    ..BEFORE
                },
                ..TOLD
            },
            Windowed {
                after_first: -1,
                ..TOLD
            },
            Windowed {
                after_last: 1,
                ..TOLD
            },
        ] {
            assert!(other_words(&told).is_some(), "{told:?}");
        }
    }
}
