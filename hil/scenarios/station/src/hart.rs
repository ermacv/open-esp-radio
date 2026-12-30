//! What the station's one hart did for a frame, of what the device counted in a window.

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
    fn no_frame_and_no_account_are_no_figure() {
        assert_eq!(by_the_frame(None, 10), Value::Null);
        assert_eq!(by_the_frame(Some(SPENT), 0)["all"]["cycles"], Value::Null);
    }
}
