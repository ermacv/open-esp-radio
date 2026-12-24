#![forbid(unsafe_code)]

//! The second hart, over the probe `esp32s31-hart-1`: tasks on two harts wake each
//! other, the one's misses are served while the other polls, hart 1's runs end and begin
//! again, two harts that trap at once leave one record, a line without a handler is closed at its first interrupt, and a hart that hangs is noticed by the program. See the README.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_host_link::CallError;
use oer_hil_services_hart_1::{
    Arbitration, Cross, Crossed, Hang, Looks, MOST_READS, Miss, Missed, OPENED, Ran, Request, Runs,
    SILENT, Stray, Strayed, TrapBoth, Which,
};
use oer_protocols_hil_protocol::{
    Service as _,
    base::{BootEvidence, End, GetBootStatus, ResetReason},
};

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
const LOST_MICROS: u32 = 5_000;

/// The runs of reads in each arbitration.
const WALKS: usize = 16;
/// A line of the PSRAM comes in about a microsecond, and an interrupt's handler may lie
/// in a read. In the random arbitration a read waited up to a millisecond (esp-idf's issue
/// 19682), or its hart took an access fault after 65 535 cycles.
const STARVED_NANOS: u64 = 20_000;

/// The runs that end and begin again.
const RESTARTS: u32 = 100;
/// The runs whose end hart 0 looks for without rest.
const LOOKS: u32 = 100_000;

/// The times both harts trap at one instant, and the most while a hart never came first: one
/// may be the slower by its place in the program.
const TRAPS: usize = 20;
const MOST_TRAPS: usize = 60;
/// `mcause`'s code of an illegal instruction, and its field.
const ILLEGAL_INSTRUCTION: u32 = 2;
const CAUSE: u32 = 0xfff;
/// The causes hart 0 reads after its own path reset the chip, and after hart 1's: a path
/// resets the other hart by itself before the chip (`0x0c`), and the chip's reset may write
/// over that (`0x03`). So `0x0c` says that hart 1 made the reset.
const RESET_BY_HART0: &[u8] = &[0x03];
const RESET_BY_HART1: &[u8] = &[0x03, 0x0c];

const CASES: &[Case] = &[
    Case {
        name: "wakes-cross",
        run: wakes_cross,
    },
    Case {
        name: "misses-beside-a-polling-hart",
        run: misses_beside_a_polling_hart,
    },
    Case {
        name: "starts-ends-and-starts",
        run: starts_ends_and_starts,
    },
    Case {
        name: "ends-under-a-looking-hart",
        run: ends_under_a_looking_hart,
    },
    Case {
        name: "a-line-without-a-handler",
        run: a_line_without_a_handler,
    },
    Case {
        name: "both-harts-trap",
        run: both_harts_trap,
    },
    Case {
        name: "a-hart-that-hangs",
        run: a_hart_that_hangs,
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
    if all.slowest0_micros.max(all.slowest1_micros) >= LOST_MICROS {
        return Some(format!(
            "a question took as long as a lost wake: {} us on hart 0, {} us on hart 1",
            all.slowest0_micros, all.slowest1_micros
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

/// The longest read of a run; none where the run says nothing of time.
fn longest_nanos(run: &Missed) -> Option<u64> {
    u64::from(run.longest_cycles)
        .checked_mul(u64::from(run.took_micros))?
        .checked_mul(1_000)?
        .checked_div(run.cycles)
}

/// What the runs in one arbitration gave.
#[derive(Debug, Default)]
struct Walks {
    runs: Vec<Missed>,
    /// The device started again in one more.
    restarted: bool,
}

impl Walks {
    fn longest_nanos(&self) -> Option<u64> {
        self.runs.iter().filter_map(longest_nanos).max()
    }

    /// Why these runs do not show that the arbitration serves both harts; none where they
    /// do.
    fn doubt(&self) -> Option<String> {
        if self.restarted {
            return Some(String::from("the device started again"));
        }
        let whole = |run: &Missed| run.reads == MOST_READS && run.polled_cycles >= run.cycles;
        if self.runs.len() != WALKS || !self.runs.iter().all(whole) {
            return Some(String::from(
                "a run is short, or hart 1 did not poll through it",
            ));
        }
        match self.longest_nanos() {
            Some(nanos) if nanos < STARVED_NANOS => None,
            longest => Some(format!("a read was kept waiting: {longest:?} ns")),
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
            Err(error) => return Err(Failure::Incomplete(format!("{arbitration:?}: {error}"))),
        }
    }
    let of = |value: fn(&Missed) -> u64| walks.runs.iter().map(value).collect::<Vec<_>>();
    cx.measure(
        format!("misses-{arbitration:?}").to_lowercase(),
        serde_json::json!({
            "restarted": walks.restarted,
            "longest_nanos": walks.runs.iter().map(longest_nanos).collect::<Vec<_>>(),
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
    let safe = walks(cx, Arbitration::Safe)?;
    // What the random one does is a record: it is no image's.
    walks(cx, Arbitration::Random)?;
    safe.doubt().map_or(Ok(()), |why| Err(Failure::Fail(why)))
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
    if looked.rounds == LOOKS && looked.slowest_micros < LOST_MICROS {
        Ok(())
    } else {
        Err(Failure::Fail(format!(
            "{} of {LOOKS} runs ended, the longest after {} us",
            looked.rounds, looked.slowest_micros
        )))
    }
}

/// The line that the probe opens, which its table has no row for.
const STRAY_LINE: u8 = 30;

fn a_line_without_a_handler(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for hart in [Which::Hart0, Which::Hart1] {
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
                line: STRAY_LINE,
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

/// What one time left: the hart whose whole record the next start was told, and the cause that
/// hart 0 read.
type Left = (u8, u8);

/// What a start was told of a time; none where it is no hart's illegal instruction.
fn left(told: &BootEvidence) -> Option<Left> {
    match &told.end {
        End::Exception(fault) if fault.trap.mcause & CAUSE == ILLEGAL_INSTRUCTION => {
            Some((fault.trap.hart, told.raw_reset_reason))
        }
        _ => None,
    }
}

/// Whether the hart that recorded may be the one that reset the chip. Hart 0's record beside a
/// reset that hart 1 made is the second hart's reset under the first one's record.
fn one_hart_s((hart, cause): Left) -> bool {
    match hart {
        0 => RESET_BY_HART0.contains(&cause),
        1 => RESET_BY_HART1.contains(&cause),
        _ => false,
    }
}

/// Why the times do not show that one hart records and resets; none where they do.
fn torn(times: &[Left]) -> Option<String> {
    if let Some(at) = times.iter().position(|&left| !one_hart_s(left)) {
        return Some(format!(
            "time {at}: the record is one hart's and the reset another's: {:x?}",
            times.get(at)
        ));
    }
    never_first(times)
        .map(|hart| format!("hart {hart} came first in none of {} times", times.len()))
}

/// A hart that came first in none of `times`.
fn never_first(times: &[Left]) -> Option<u8> {
    [0, 1]
        .into_iter()
        .find(|hart| times.iter().all(|(recorded, _)| recorded != hart))
}

fn both_harts_trap(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut times = Vec::new();
    for time in 0..MOST_TRAPS {
        if time >= TRAPS && never_first(&times).is_none() {
            break;
        }
        cx.call(TrapBoth, ANSWER)?;
        cx.follow_restart()?;
        let told = cx.call(GetBootStatus, ANSWER)?;
        let Some(left) = left(&told) else {
            return Err(Failure::Fail(format!(
                "time {time}: expected one hart's trap, read the cause {:#04x} and {:?}",
                told.raw_reset_reason, told.end
            )));
        };
        times.push(left);
    }
    cx.measure(
        "recorded",
        times
            .iter()
            .map(|(hart, cause)| serde_json::json!({ "hart": hart, "cause": cause }))
            .collect::<serde_json::Value>(),
    );
    torn(&times).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

fn a_hart_that_hangs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(Hang, ANSWER)?;
    cx.follow_restart()?;
    let told = cx.call(GetBootStatus, ANSWER)?;
    cx.measure(
        "told",
        serde_json::json!({
            "cause": told.raw_reset_reason,
            "end": format!("{:?}", told.end),
        }),
    );
    match &told.end {
        End::Program { reason }
            if reason.as_str() == SILENT && told.reset_reason == ResetReason::Software =>
        {
            Ok(())
        }
        end => Err(Failure::Fail(format!(
            "expected the program's end by {SILENT}, read {:?} and {end:?}",
            told.reset_reason
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                slowest0_micros: LOST_MICROS,
                ..RUN
            },
            Crossed {
                slowest1_micros: LOST_MICROS,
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
        assert_eq!(torn(&[(0, 0x03), (1, 0x03), (1, 0x0c)]), None);
        // The second hart reset the chip under the first one's record.
        assert!(torn(&[(1, 0x03), (0, 0x0c)]).unwrap().contains("time 1"));
        // A watchdog's reset, and a hart the chip has not.
        for other in [(0, 0x10), (1, 0x10), (1, 0x1a), (2, 0x03)] {
            assert!(
                torn(&[(0, 0x03), (1, 0x0c), other])
                    .unwrap()
                    .contains("time 2")
            );
        }
        // Each hart is first at least once.
        assert!(torn(&[(1, 0x0c); 3]).unwrap().contains("hart 0"));
        assert!(torn(&[(0, 0x03); 3]).unwrap().contains("hart 1"));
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
        assert_eq!(longest_nanos(&late), Some(STARVED_NANOS));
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
        let restarted = Walks {
            restarted: true,
            ..sixteen(WALK)
        };
        assert!(restarted.doubt().is_some());
    }
}
