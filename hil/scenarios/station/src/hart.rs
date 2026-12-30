//! What the station's one hart did for a frame, of what the device counted in a window.

use std::collections::BTreeMap;

use oer_hil_host_harness::names::short;
use oer_hil_host_harness::{Owned, Owner};
use oer_hil_services_station::{Bus, Spent, Work};
use serde_json::{Value, json};

/// The account of a window in which `frames` came to the program or went from it; nothing of a device that keeps none.
///
/// The hart's cycles are what its counter gave, and `counted_per_us` says whether that ran in the wait too.
pub fn by_the_frame(spent: Option<Spent>, frames: u64) -> Value {
    let Some(spent) = spent else {
        return Value::Null;
    };
    let each = |count: u64| count.checked_div(frames);
    let part = |work: Work| {
        json!({
            "cycles": each(work.cycles),
            "instructions": each(work.instructions),
            "entries_of_a_thousand_frames": each(u64::from(work.entries).saturating_mul(1_000)),
        })
    };
    let bus = |bus: Bus| {
        json!({
            "lines_of_a_thousand_frames": each(u64::from(bus.lines_filled).saturating_mul(1_000)),
            "cycles_waited": each(bus.cycles_waited.into()),
            "overflowed": bus.overflowed,
        })
    };
    json!({
        "frames": frames,
        "us": spent.us,
        "idle_us": spent.idle_us,
        "counted_per_us": spent.all.cycles.checked_div(spent.us.into()),
        "all": part(spent.all),
        "handlers": part(spent.handlers),
        "level": part(spent.level),
        "below": part(below(&spent)),
        "code": bus(spent.code),
        "data": bus(spent.data),
    })
}

/// How many functions are told by their names.
const FUNCTIONS: usize = 60;

/// Whose the hart's cycles were that it did not wait for an interrupt: of `frames`, by the ticks of a sampler. A cycle that
/// waited for code or for data is of the function that waited.
pub fn by_the_owner(owned: &[Owned], spent: &Spent, frames: u64) -> Value {
    let works = || owned.iter().filter(|owned| owned.owner != Owner::Wait);
    let all: u64 = works().map(|owned| u64::from(owned.samples)).sum();
    let ticks: u64 = owned.iter().map(|owned| u64::from(owned.samples)).sum();
    let busy = u128::from(spent.all.cycles)
        .saturating_mul(spent.us.saturating_sub(spent.idle_us).into())
        .checked_div(spent.us.into())
        .unwrap_or(0);
    let cycles = |samples: u64| {
        busy.saturating_mul(samples.into())
            .checked_div(u128::from(all).saturating_mul(frames.into()))
            .and_then(|cycles| u64::try_from(cycles).ok())
    };
    let mut groups = BTreeMap::<_, u64>::new();
    for owned in works() {
        let group = groups.entry((owned.level, owned.owner)).or_default();
        *group = group.saturating_add(owned.samples.into());
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, samples)| core::cmp::Reverse(*samples));
    let groups: Vec<_> = groups
        .into_iter()
        .map(|((level, owner), samples)| {
            let owner = match owner {
                Owner::Of(group) => format!("{group:?}"),
                other => format!("{other:?}"),
            };
            json!([level, owner.to_lowercase(), cycles(samples)])
        })
        .collect();
    let functions: Vec<_> = works()
        .take(FUNCTIONS)
        .map(|owned| {
            json!([
                owned.level,
                short(&owned.function),
                cycles(owned.samples.into())
            ])
        })
        .collect();
    json!({
        "ticks": ticks,
        "ticks_of_work": all,
        "cycles_of_a_frame_by_level_and_owner": groups,
        "functions": functions,
    })
}

/// The hart's work below the radio's level: the network, the program and the console, and the wait where its cycles count.
const fn below(spent: &Spent) -> Work {
    let Spent {
        all,
        level,
        handlers,
        ..
    } = spent;
    Work {
        cycles: all
            .cycles
            .saturating_sub(level.cycles)
            .saturating_sub(handlers.cycles),
        instructions: all
            .instructions
            .saturating_sub(level.instructions)
            .saturating_sub(handlers.instructions),
        entries: 0,
    }
}

#[cfg(test)]
mod tests {
    use oer_hil_host_harness::names::Group;

    use super::*;

    const fn work(cycles: u64, instructions: u64, entries: u32) -> Work {
        Work {
            cycles,
            instructions,
            entries,
        }
    }

    const BUS: Bus = Bus {
        lines_filled: 30,
        cycles_waited: 4_000,
        overflowed: false,
    };

    const SPENT: Spent = Spent {
        us: 100,
        idle_us: 10,
        all: work(32_000, 12_000, 0),
        level: work(9_000, 4_000, 5),
        handlers: work(1_000, 400, 20),
        code: BUS,
        data: BUS,
    };

    #[test]
    fn what_is_not_the_levels_nor_the_handlers_is_below_them() {
        let told = by_the_frame(Some(SPENT), 10);
        let at = |of: &str, what: &str| told[of][what].as_u64();
        assert_eq!(at("below", "cycles"), Some(2_200));
        assert_eq!(at("below", "instructions"), Some(760));
        assert_eq!(at("level", "entries_of_a_thousand_frames"), Some(500));
        assert_eq!(at("code", "lines_of_a_thousand_frames"), Some(3_000));
        assert_eq!(told["counted_per_us"].as_u64(), Some(320));
    }

    #[test]
    fn an_owner_has_its_part_of_the_cycles_that_did_not_wait() {
        let owned = |level, owner, function: &str, samples| Owned {
            level: Some(level),
            owner,
            function: function.to_owned(),
            samples,
        };
        let samples = [
            owned(0, Owner::Wait, "x::wait", 10),
            owned(63, Owner::Of(Group::Engine), "x::intake", 60),
            owned(63, Owner::Of(Group::Engine), "x::publish", 20),
            owned(0, Owner::Of(Group::Network), "x::input", 20),
        ];
        // 90 us of 100 are work: 28 800 cycles, 2 880 a frame.
        let told = by_the_owner(&samples, &SPENT, 10);
        assert_eq!(told["ticks"].as_u64(), Some(110));
        assert_eq!(
            told["cycles_of_a_frame_by_level_and_owner"],
            json!([[63, "engine", 2_304], [0, "network", 576]])
        );
        assert_eq!(told["functions"][1], json!([63, "x::publish", 576]));
    }

    #[test]
    fn no_frame_and_no_account_are_no_figure() {
        assert_eq!(by_the_frame(None, 10), Value::Null);
        assert_eq!(by_the_frame(Some(SPENT), 0)["all"]["cycles"], Value::Null);
    }
}
