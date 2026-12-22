//! The profile's own check on the stand (`tasks/729`), over the probe
//! `esp32s31-profile-shares`: the image spends known shares of its hart's
//! time in two functions, and the profile has to say them.
//!
//! The bound is from before the run: of 4 000 samples a share of 60 per cent has
//! a standard error of 0.8 points, and a case asks for 3.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use std::time::Duration;

use oer_hil_services_profile_shares::{
    HANDLER_MICROS, Request, Spin, Spun, THREAD_MICROS, TURN_MICROS,
};
use oer_protocols_hil_protocol::Service as _;
use oer_tools_hil_harness::{Case, Cx, Failure, Group, Permille, Scenario, Table, check};
use serde_json::json;

/// The sampler's period, which the turns' own is no multiple of: ticks that
/// ran in step with the turns would tell one place of them.
const PERIOD_MICROS: u32 = 251;
/// The turns of a run: some 4 000 samples.
const TURNS: u16 = 20;
/// How far a share may lie from the known one: 3 points.
const BOUND: u32 = 30;
/// The run and its answer.
const ANSWER: Duration = Duration::from_secs(10);

const SCENARIO: Scenario = Scenario::new(
    "profile-shares",
    "esp32s31-profile-shares",
    &[
        oer_hil_services_profile::sampler::Request::KEYS,
        Request::KEYS,
    ],
)
.profiled(PERIOD_MICROS);

const CASES: [Case; 2] = [
    Case {
        name: "known-shares",
        run: known_shares,
    },
    Case {
        name: "cost",
        run: cost,
    },
];

fn main() -> oer_tools_hil_harness::Main {
    oer_tools_hil_harness::main(&SCENARIO, &[Group::any(&CASES)])
}

/// The share of the function whose name ends with `name`, at one level alone,
/// and that level.
fn share(table: &Table, name: &str) -> Result<(u8, Permille), Failure> {
    let shares = table
        .shares()
        .map_err(|missed| Failure::Fail(missed.to_string()))?;
    let rows: Vec<_> = table
        .rows()
        .iter()
        .filter(|row| {
            row.function
                .as_deref()
                .is_some_and(|function| function.ends_with(name))
        })
        .collect();
    match rows.as_slice() {
        [row] => Ok((row.level, shares.of(row.samples))),
        rows => Err(Failure::Fail(format!(
            "{} rows of `{name}`, not one",
            rows.len()
        ))),
    }
}

/// The share of `micros` a turn.
const fn known(micros: u32) -> u32 {
    match micros.checked_div(TURN_MICROS / 1000) {
        Some(thousandths) => thousandths,
        None => 0,
    }
}

/// Each function has the share it was given, at its own level, and the rest is
/// neither's.
fn known_shares(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(Spin { turns: TURNS }, ANSWER)?;
    let table = cx.profile()?;
    let (thread, thread_share) = share(&table, "::thread_spins")?;
    let (handler, handler_share) = share(&table, "::handler_spins")?;
    cx.measure(
        "shares",
        json!({
            "thread": thread_share.0,
            "handler": handler_share.0,
            "levels": [thread, handler],
        }),
    );
    for (name, share, micros) in [
        ("thread_spins", thread_share, THREAD_MICROS),
        ("handler_spins", handler_share, HANDLER_MICROS),
    ] {
        check(
            share.0.abs_diff(known(micros)) <= BOUND,
            format!("{name}: {share} per cent of {}", Permille(known(micros))),
        )?;
    }
    check(
        thread == 0 && handler > 0,
        format!("the levels are {thread} and {handler}"),
    )
}

/// What a tick takes of the hart: the rounds of the task's loop that are
/// missing while the sampler runs, over the ticks of that time.
fn cost(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let with = cx.call(Spin { turns: TURNS }, ANSWER)?;
    cx.profile()?;
    let without = cx.call(Spin { turns: TURNS }, ANSWER)?;
    let nanos = nanos_a_tick(&with, &without)
        .ok_or_else(|| Failure::Fail(format!("{with:?} against {without:?}")))?;
    cx.measure("nanos-a-tick", json!(nanos));
    Ok(())
}

/// The nanoseconds a tick takes; `None` where the loop was no slower with it.
fn nanos_a_tick(with: &Spun, without: &Spun) -> Option<u64> {
    let missing = without.rounds.checked_sub(with.rounds)?;
    u64::from(missing)
        .saturating_mul(u64::from(PERIOD_MICROS).saturating_mul(1000))
        .checked_div(u64::from(without.rounds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_s_cost_is_the_missing_part_of_its_period() {
        let spun = |rounds| Spun {
            cycles: 0,
            cycles_a_micro: 320,
            rounds,
        };
        // One per cent of 251 us.
        assert_eq!(nanos_a_tick(&spun(990), &spun(1000)), Some(2_510));
        assert_eq!(nanos_a_tick(&spun(1001), &spun(1000)), None);
        assert_eq!(nanos_a_tick(&spun(0), &spun(0)), None);
    }

    #[test]
    fn the_known_shares_are_60_and_20_per_cent() {
        assert_eq!((known(THREAD_MICROS), known(HANDLER_MICROS)), (600, 200));
    }
}
