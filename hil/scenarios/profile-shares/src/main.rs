//! The profile's own check on the stand, over the probe
//! `esp32s31-profile-shares`: the image spends known shares of each hart's
//! time in two functions, and the profile has to say them.
//!
//! The bound is from before the run: of 4 000 samples a share of 60 per cent has
//! a standard error of 0.8 points, and a case asks for 3.
#![forbid(unsafe_code)]

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Permille, Scenario, Table, check};
use oer_hil_services_profile_shares::{HANDLER, LONG, Request, Spin, Spun, THREAD, TURN};
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

/// The sampler's period, which the turns' own is no multiple of: ticks that
/// ran in step with the turns would tell one place of them. Half as often the samples fill the link, and a host that is
/// busy with something else loses some.
const PERIOD: Duration = Duration::from_micros(501);
/// The turns of a run: some 4 000 samples.
const TURNS: u16 = 40;
/// How far a share may lie from the known one: 3 points.
const BOUND: Permille = Permille(30);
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
.profiled(PERIOD);

const CASES: [Case; 3] = [
    Case {
        name: "known-shares",
        within: Duration::from_secs(60),
        run: known_shares,
    },
    Case {
        name: "hart-1",
        within: Duration::from_secs(60),
        run: hart_1,
    },
    Case {
        name: "cost",
        within: Duration::from_secs(60),
        run: cost,
    },
];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[Group::any(&CASES)])
}

/// The share of the function whose name ends with `name`, at one level alone,
/// and that level.
fn share(table: &Table, name: &str) -> Result<(Option<u8>, Permille), Failure> {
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

/// The share that `span` has of a turn.
fn known(span: Duration) -> Permille {
    let share = span
        .as_nanos()
        .saturating_mul(1_000)
        .checked_div(TURN.as_nanos());
    Permille(
        share
            .and_then(|share| u32::try_from(share).ok())
            .unwrap_or(0),
    )
}

/// Each function has the share it was given, at its own level, and the rest is
/// neither's.
fn known_shares(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(Spin { turns: TURNS }, ANSWER)?;
    let table = cx.profile()?.hart0;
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
    near("thread_spins", thread_share, THREAD)?;
    near("handler_spins", handler_share, HANDLER)?;
    check(
        thread == Some(0) && handler > Some(0),
        format!("the levels are {thread:?} and {handler:?}"),
    )
}

/// `share` of the function `name` is within the bound of its `span` a turn.
fn near(name: &str, share: Permille, span: Duration) -> Result<(), Failure> {
    let known = known(span);
    check(
        share.0.abs_diff(known.0) <= BOUND.0,
        format!("{name}: {share} per cent of {known}"),
    )
}

/// The same of hart 1, which the sampler sees from hart 0: its two functions have all of its
/// time, and it is not interrupted.
fn hart_1(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.call(Spin { turns: TURNS }, ANSWER)?;
    let table = cx
        .profile()?
        .hart1
        .ok_or_else(|| Failure::Fail("the ticks tell nothing of hart 1".to_owned()))?;
    let (_, long) = share(&table, "::long_spins")?;
    let (_, short) = share(&table, "::short_spins")?;
    cx.measure("shares", json!({ "long": long.0, "short": short.0 }));
    near("long_spins", long, LONG)?;
    near("short_spins", short, TURN.saturating_sub(LONG))
}

/// What a tick takes of the hart: the rounds of the task's loop that are
/// missing while the sampler runs, over the ticks of that time.
fn cost(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let with = cx.call(Spin { turns: TURNS }, ANSWER)?;
    cx.profile()?;
    let without = cx.call(Spin { turns: TURNS }, ANSWER)?;
    let took = a_tick_takes(&with, &without)
        .ok_or_else(|| Failure::Fail(format!("{with:?} against {without:?}")))?;
    cx.measure("nanos-a-tick", json!(u64::try_from(took.as_nanos()).ok()));
    Ok(())
}

/// What a tick takes; `None` where the loop was no slower with it.
fn a_tick_takes(with: &Spun, without: &Spun) -> Option<Duration> {
    let missing = without.rounds.checked_sub(with.rounds)?;
    PERIOD.saturating_mul(missing).checked_div(without.rounds)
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
        // One per cent of 501 us.
        let took = Duration::from_nanos(5_010);
        assert_eq!(a_tick_takes(&spun(990), &spun(1000)), Some(took));
        assert_eq!(a_tick_takes(&spun(1001), &spun(1000)), None);
        assert_eq!(a_tick_takes(&spun(0), &spun(0)), None);
    }

    #[test]
    fn the_known_shares_are_60_20_and_70_per_cent() {
        assert_eq!(
            [THREAD, HANDLER, LONG].map(known),
            [600, 200, 700].map(Permille)
        );
    }
}
