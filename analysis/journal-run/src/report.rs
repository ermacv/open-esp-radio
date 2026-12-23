//! The access plane of two views printed: its verdict with the first
//! place the sides part and each side's entries around it, the time a side
//! asked between them included. Each side is printed under the label its
//! caller gives, and a side that knows the functions its entries were made
//! in places them there. An entry of either plane is printed by
//! [`viewed`].

use oer_portable_machine_model::{Access, Direction, EntryIndex, Width};
use oer_portable_values_address_space::{Address, Image};

use crate::planes::{self, Ended, Mark, Parting, Planed, Time, Viewed};

#[cfg(test)]
mod tests;

/// A comparison's verdict.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub enum Verdict {
    /// Both planes the same.
    Same,
    /// Neither side made an access: nothing was compared, which is not
    /// the same.
    NothingCompared,
    /// A plane differs.
    Differs,
    /// A side did not run to its end.
    Stopped,
}

/// One side of a comparison: its label, its view, and the functions its
/// entries were made in, where it knows them: the address each run of its
/// entries was made from, with the index of the record's entry it begins
/// at.
#[derive(Clone, Copy, Debug)]
pub struct Side<'s> {
    pub label: &'s str,
    pub view: &'s [Viewed],
    pub functions: Option<&'s [(EntryIndex, Address<Image>)]>,
}

fn access(access: &Access) -> String {
    let width = match access.width {
        Width::Word => "word",
        Width::Byte => "byte",
    };
    let direction = match access.direction {
        Direction::Read => "read ",
        Direction::Write => "write",
    };
    format!(
        "{direction} {width} {}+{:#05x} = {:#010x}",
        access.region.name(),
        access.offset,
        access.value
    )
}

/// A mark as printed: a length asked for in microseconds, any other by
/// its derived form.
pub fn shown(mark: &Mark) -> String {
    match mark {
        Mark::Settle(asked) => format!("Settle({})", asked.as_micros()),
        Mark::Timer(asked) => format!("Timer({})", asked.as_micros()),
        Mark::Hold(asked) => format!("Hold({})", asked.as_micros()),
        other => format!("{other:?}"),
    }
}

fn time(time: &Time, samples: u32) -> String {
    match time {
        Time::Hold(asked) => format!("hold {} µs", asked.as_micros()),
        Time::Timer(asked) => format!("timer {} µs", asked.as_micros()),
        Time::Wait { word, bound, ended } => format!(
            "wait {}+{:#05x}, bound {}, {}, {samples} samples",
            word.region.name(),
            word.offset,
            bound.map_or_else(
                || "none".to_owned(),
                |asked| format!("{} µs", asked.as_micros())
            ),
            match ended {
                Ended::Ready => "ready",
                Ended::RanOut => "ran out",
            },
        ),
        Time::Unplaced(mark) => format!("unplaced mark {}", shown(mark)),
    }
}

/// An entry of a view as a report prints it; `(ended)` for none.
pub fn viewed(viewed: Option<&Viewed>) -> String {
    match viewed {
        None => "(ended)".to_owned(),
        Some(Viewed {
            entry: Planed::Access(entry),
            ..
        }) => access(entry),
        Some(Viewed {
            entry: Planed::Time(entry),
            samples,
            ..
        }) => time(entry, *samples),
    }
}

/// The function in force at record entry `at`, by `functions` (the address
/// each run of entries was made from, with the index of the entry it
/// begins at), named by `names` or by its address.
pub fn made_in<'n>(
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    functions: &[(EntryIndex, Address<Image>)],
    at: EntryIndex,
) -> String {
    functions
        .iter()
        .take_while(|(from, _)| *from <= at)
        .last()
        .map_or_else(
            || "(before its first access)".to_owned(),
            |&(_, pc)| names(pc).map_or_else(|| format!("{pc:#010x}"), str::to_owned),
        )
}

/// `   in <function>` of `side`'s record entry `at`, where `side` knows its
/// functions and has an entry there.
fn in_function<'n>(
    side: Side<'_>,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    at: Option<EntryIndex>,
) -> String {
    match (side.functions, at) {
        (Some(functions), Some(at)) => format!("   in {}", made_in(names, functions, at)),
        _ => String::new(),
    }
}

/// The accesses each side prints before and after the one where the sides
/// part.
pub const AROUND: usize = 3;

/// The entries of `view` from its access `index - AROUND` to its access
/// `index + AROUND` (both planes: the time a side asked between them
/// shows), each by its record entry.
fn around(view: &[Viewed], index: usize) -> &[Viewed] {
    let positions: Vec<usize> = view
        .iter()
        .enumerate()
        .filter(|(_, viewed)| planes::of_accesses(viewed))
        .map(|(position, _)| position)
        .collect();
    let (Some(&last_access), Some(&first)) = (
        positions.last(),
        positions.get(index.saturating_sub(AROUND)),
    ) else {
        return &[];
    };
    let last = positions
        .get(index.saturating_add(AROUND))
        .copied()
        .unwrap_or(last_access);
    view.get(first..=last).unwrap_or(&[])
}

/// Each side's entries around access `index`, each by its record entry and,
/// where the side knows them, its function.
fn surroundings<'n>(
    out: &mut String,
    sides: [Side<'_>; 2],
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    index: usize,
) {
    for side in sides {
        out.push_str(&format!("           {} around it:\n", side.label));
        for entry in around(side.view, index) {
            out.push_str(&format!(
                "             #{:<7} {}{}\n",
                entry.at.get(),
                viewed(Some(entry)),
                in_function(side, names, Some(entry.at))
            ));
        }
    }
}

fn accesses<'n>(
    out: &mut String,
    (first, second): (Side<'_>, Side<'_>),
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    parting: Option<Parting>,
) {
    let count = |view: &[Viewed]| view.iter().filter(|v| planes::of_accesses(v)).count();
    let (first_count, second_count) = (count(first.view), count(second.view));
    match parting {
        None => out.push_str(&format!("  accesses same ({first_count} entries)\n")),
        Some(parting) => {
            out.push_str(&format!(
                "  accesses differ at {} ({} {first_count} entries, {} {second_count})\n",
                parting.index, first.label, second.label
            ));
            for (side, entry) in [(first, parting.first), (second, parting.second)] {
                out.push_str(&format!(
                    "           {:<6} {}{}\n",
                    side.label,
                    viewed(entry.as_ref()),
                    in_function(side, names, entry.map(|entry| entry.at))
                ));
            }
            surroundings(out, [first, second], names, parting.index);
        }
    }
}

/// Write the access plane of `first` and `second` to `out`: the first
/// access where they part and each side's entries around it, each side's
/// entries placed in its functions where it knows them, named by `names`;
/// [`Verdict::Same`] or [`Verdict::Differs`]. The time plane is its
/// caller's, which knows how the two records align past that access.
pub fn access_plane<'n>(
    out: &mut String,
    first: Side<'_>,
    second: Side<'_>,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
) -> Verdict {
    let parting = planes::first_parting(first.view, second.view);
    accesses(out, (first, second), names, parting);
    if parting.is_some() {
        Verdict::Differs
    } else {
        Verdict::Same
    }
}
