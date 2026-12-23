#![forbid(unsafe_code)]

//! The second hart, over the probe `esp32s31-hart-1`: tasks on two harts wake each
//! other, and a hart that hangs is noticed by the program. See the README.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_services_hart_1::{Cross, Crossed, Hang, Request, SILENT};
use oer_protocols_hil_protocol::{
    Service as _,
    base::{End, GetBootStatus, ResetReason},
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

const CASES: &[Case] = &[
    Case {
        name: "wakes-cross",
        run: wakes_cross,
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
}
