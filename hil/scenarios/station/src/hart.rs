//! What the station's one hart did for a frame, of what the device counted in a window.

use std::collections::BTreeMap;
use std::fmt;

use oer_build_repository_owners::Owner;
use oer_hil_host_harness::Owned;
use oer_hil_host_harness::names::short;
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
pub fn by_the_owner(owned: &[Owned<Owner>], spent: &Spent, frames: u64) -> Value {
    let works = || {
        owned
            .iter()
            .filter(|owned| owned.owner != Some(Owner::Wait))
    };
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
                Some(Owner::Of(group)) => format!("{group:?}"),
                Some(Owner::Wait) => "wait".to_owned(),
                None => "nobody".to_owned(),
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

/// What an instruction costs beside the waits for code and for data, in thousandths of a cycle: one figure for a datagram and
/// a segment, sent and received, at 20 and 40 MHz and over three layouts, and what is left by it is 3.4 of a hundred at
/// the most.
///
/// SOURCE(esp32s31): `HW_S31_CYCLES_OF_AN_INSTRUCTION_20261230`.
const AN_INSTRUCTION: u64 = 1_973;

/// Where a tick found the hart, by the level that it interrupted.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Place {
    /// The radio's level: its one task.
    Level,
    /// The network, the program, the console and the handlers of the application's level.
    Below,
    /// The handlers of the radio's level.
    Handlers,
}

impl Place {
    /// By the raw level of a tick, whose upper three bits are the level.
    /// The image's table has them so: the application's handlers 1, the radio's task 2, its handlers 4.
    const fn of(raw: u8) -> Self {
        match raw.div_ceil(32) {
            0 | 1 => Self::Below,
            2 => Self::Level,
            _ => Self::Handlers,
        }
    }
}

/// Where one hart's time goes, a frame: what a person reads. Its rows of owners are all of the cycles that the hart did not
/// wait for an interrupt; the rows behind them are the same cycles by what they went for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    frames: u64,
    /// Of a thousand, the hart's wait for an interrupt.
    waits: u64,
    /// The ticks that the owners are told by.
    ticks: u64,
    owners: Vec<(Place, String, Part)>,
    all: Part,
    code: u64,
    /// Lines of a thousand frames.
    code_lines: u64,
    data: u64,
    data_lines: u64,
    /// The cache's counters are not exact.
    overflowed: bool,
}

/// A frame's part.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Part {
    cycles: u64,
    instructions: u64,
}

impl Table {
    /// None without a frame or without a tick of work.
    pub fn of(owned: &[Owned<Owner>], spent: &Spent, frames: u64) -> Option<Self> {
        let part = |whole: u64, of: u64, all: u64| {
            u128::from(whole)
                .saturating_mul(of.into())
                .checked_div(u128::from(all).saturating_mul(frames.into()))
                .and_then(|part| u64::try_from(part).ok())
        };
        let mut owners = BTreeMap::<(Place, String), u64>::new();
        let mut places = BTreeMap::<Place, u64>::new();
        for owned in owned {
            let name = match owned.owner {
                Some(Owner::Wait) => continue,
                Some(Owner::Of(group)) => format!("{group:?}").to_lowercase(),
                None => "used by several".to_owned(),
            };
            let place = Place::of(owned.level.unwrap_or(0));
            for count in [
                owners.entry((place, name)).or_default(),
                places.entry(place).or_default(),
            ] {
                *count = count.saturating_add(owned.samples.into());
            }
        }
        let ticks: u64 = places.values().sum();
        if ticks == 0 {
            return None;
        }
        let us = u64::from(spent.us);
        let busy = part(
            spent.all.cycles,
            us.saturating_sub(spent.idle_us.into()),
            us,
        )?
        .saturating_mul(frames);
        let instructions = |place| match place {
            Place::Level => spent.level.instructions,
            Place::Handlers => spent.handlers.instructions,
            Place::Below => below(spent).instructions,
        };
        let mut owners = owners
            .into_iter()
            .map(|((place, name), samples)| {
                let at_place = places.get(&place).copied().unwrap_or(0);
                let part = Part {
                    cycles: part(busy, samples, ticks)?,
                    instructions: part(instructions(place), samples, at_place)?,
                };
                Some((place, name, part))
            })
            .collect::<Option<Vec<_>>>()?;
        owners.sort_by_key(|(_, _, part)| core::cmp::Reverse(part.cycles));
        let each = |count: u64| count.checked_div(frames);
        Some(Self {
            frames,
            waits: u64::from(spent.idle_us)
                .saturating_mul(1_000)
                .checked_div(us)?,
            ticks,
            owners,
            all: Part {
                cycles: each(busy)?,
                instructions: each(spent.all.instructions)?,
            },
            code: each(spent.code.cycles_waited.into())?,
            code_lines: each(u64::from(spent.code.lines_filled).saturating_mul(1_000))?,
            data: each(spent.data.cycles_waited.into())?,
            data_lines: each(u64::from(spent.data.lines_filled).saturating_mul(1_000))?,
            overflowed: spent.code.overflowed || spent.data.overflowed,
        })
    }

    /// What the instructions take beside the waits.
    const fn executed(&self) -> u64 {
        self.all.instructions.saturating_mul(AN_INSTRUCTION) / 1_000
    }

    /// The cycles that no row has, or that the rows have too many.
    fn left(&self) -> i128 {
        i128::from(self.all.cycles)
            .saturating_sub(self.executed().into())
            .saturating_sub(self.code.into())
            .saturating_sub(self.data.into())
    }

    /// `part` of the hart's cycles, with a tenth.
    fn share(&self, part: i128) -> String {
        let tenths = part
            .saturating_mul(1_000)
            .checked_div(self.all.cycles.into())
            .unwrap_or(0);
        let sign = if tenths < 0 { "-" } else { "" };
        let tenths = tenths.unsigned_abs();
        format!("{sign}{}.{} %", tenths / 10, tenths % 10)
    }
}

impl fmt::Display for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tenth =
            |thousandths: u64| format!("{}.{}", thousandths / 1_000, thousandths / 100 % 10);
        writeln!(
            f,
            "  where one hart's time goes, for each of {} frames; by {} ticks",
            self.frames, self.ticks
        )?;
        writeln!(
            f,
            "    {:<34}{:>9}{:>10}{:>14}",
            "", "cycles", "", "instructions"
        )?;
        for (place, name, part) in &self.owners {
            let place = match place {
                Place::Level => "the radio's level",
                Place::Below => "below it",
                Place::Handlers => "its handlers",
            };
            let who = format!("{place}: {name}");
            let share = self.share(part.cycles.into());
            writeln!(
                f,
                "    {who:<34}{:>9}{share:>10}{:>14}",
                part.cycles,
                format!("~{}", part.instructions)
            )?;
        }
        writeln!(
            f,
            "    {:<34}{:>9}{:>10}{:>14}",
            "in all", self.all.cycles, "", self.all.instructions
        )?;
        writeln!(f, "    the same cycles by what they went for:")?;
        let (code, data) = (tenth(self.code_lines), tenth(self.data_lines));
        for (what, cycles) in [
            ("the instructions".to_owned(), i128::from(self.executed())),
            (format!("the wait for code, {code} lines"), self.code.into()),
            (format!("the wait for data, {data} lines"), self.data.into()),
            ("left".to_owned(), self.left()),
        ] {
            writeln!(f, "    {what:<34}{cycles:>9}{:>10}", self.share(cycles))?;
        }
        if self.overflowed {
            writeln!(
                f,
                "    a counter of the cache overflowed: the waits are not exact"
            )?;
        }
        write!(
            f,
            "    beside them the hart waited for an interrupt, {} % of the time",
            format_args!("{}.{}", self.waits / 10, self.waits % 10)
        )
    }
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
    use oer_build_repository_owners::Group;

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
            owned(0, Some(Owner::Wait), "x::wait", 10),
            owned(63, Some(Owner::Of(Group::Engine)), "x::intake", 60),
            owned(63, Some(Owner::Of(Group::Engine)), "x::publish", 20),
            owned(0, Some(Owner::Of(Group::Network)), "x::input", 20),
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

    /// 100 us of which ten were waited for an interrupt: 28 800 cycles of ten frames.
    #[test]
    fn a_table_has_each_cycle_once_by_its_owner_and_once_by_its_cause() {
        let owned = |level, owner, samples| Owned {
            level: Some(level),
            owner,
            function: String::new(),
            samples,
        };
        let samples = [
            owned(0, Some(Owner::Wait), 10),
            owned(63, Some(Owner::Of(Group::Engine)), 60),
            owned(63, None, 20),
            // A handler of the application's level is below the radio's.
            owned(31, Some(Owner::Of(Group::Network)), 5),
            owned(0, Some(Owner::Of(Group::Network)), 14),
            owned(127, Some(Owner::Of(Group::Driver)), 1),
        ];
        let table = Table::of(&samples, &SPENT, 10).unwrap();
        let row = |place, name: &str, cycles, instructions| {
            let part = Part {
                cycles,
                instructions,
            };
            (place, name.to_owned(), part)
        };
        assert_eq!(
            table.owners,
            [
                row(Place::Level, "engine", 1_728, 300),
                row(Place::Level, "used by several", 576, 100),
                row(Place::Below, "network", 547, 760),
                row(Place::Handlers, "driver", 28, 40),
            ]
        );
        assert_eq!((table.all.cycles, table.all.instructions), (2_880, 1_200));
        // 2 880 less 1 200 instructions of 1.973, 400 of code and 400 of data.
        assert_eq!((table.executed(), table.left()), (2_367, -287));
        assert_eq!(table.share(table.left()), "-9.9 %");
        assert_eq!((table.waits, table.code_lines), (100, 3_000));
    }

    #[test]
    fn a_window_without_a_frame_or_a_tick_has_no_table() {
        assert_eq!(Table::of(&[], &SPENT, 10), None);
        let tick = [Owned {
            level: Some(63),
            owner: Some(Owner::Of(Group::Engine)),
            function: String::new(),
            samples: 1,
        }];
        assert_eq!(Table::of(&tick, &SPENT, 0), None);
    }

    #[test]
    fn no_frame_and_no_account_are_no_figure() {
        assert_eq!(by_the_frame(None, 10), Value::Null);
        assert_eq!(by_the_frame(Some(SPENT), 0)["all"]["cycles"], Value::Null);
    }
}
