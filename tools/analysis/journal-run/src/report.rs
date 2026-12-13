//! The two planes of two views printed: the access plane's verdict with
//! the first place the sides part and each side's entries around it, and
//! each place of the time plane where they differ. Each side is printed
//! under the label its caller gives, and a side that knows the functions
//! its entries were made in places them there.

use oer_tools_test_journal::{Access, Direction, Width};

use crate::planes::{self, Ended, Parting, Planed, Time, Viewed};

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
    pub functions: Option<&'s [(usize, u32)]>,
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

fn time(time: &Time, samples: u32) -> String {
    match time {
        Time::Hold(micros) => format!("hold {micros} µs"),
        Time::Timer(micros) => format!("timer {micros} µs"),
        Time::Wait { word, bound, ended } => format!(
            "wait {}+{:#05x}, bound {}, {}, {samples} samples",
            word.region.name(),
            word.offset,
            bound.map_or_else(|| "none".to_owned(), |micros| format!("{micros} µs")),
            match ended {
                Ended::Ready => "ready",
                Ended::RanOut => "ran out",
            },
        ),
        Time::Unplaced(mark) => format!("unplaced mark {mark:?}"),
    }
}

fn viewed(viewed: Option<&Viewed>) -> String {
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
    names: &impl Fn(u32) -> Option<&'n str>,
    functions: &[(usize, u32)],
    at: usize,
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
    names: &impl Fn(u32) -> Option<&'n str>,
    at: Option<usize>,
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
    names: &impl Fn(u32) -> Option<&'n str>,
    index: usize,
) {
    for side in sides {
        out.push_str(&format!("           {} around it:\n", side.label));
        for entry in around(side.view, index) {
            out.push_str(&format!(
                "             #{:<7} {}{}\n",
                entry.at,
                viewed(Some(entry)),
                in_function(side, names, Some(entry.at))
            ));
        }
    }
}

fn accesses<'n>(
    out: &mut String,
    (first, second): (Side<'_>, Side<'_>),
    names: &impl Fn(u32) -> Option<&'n str>,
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

/// The record index of the access `n` of `view` (counted from 1), or of its
/// first entry: where a place of the time plane lies in its functions.
fn nth_access(view: &[Viewed], after: usize) -> usize {
    view.iter()
        .filter(|viewed| planes::of_accesses(viewed))
        .nth(after.saturating_sub(1))
        .map_or(0, |viewed| viewed.at)
}

fn entries(view: &[Viewed]) -> String {
    if view.is_empty() {
        return "nothing".to_owned();
    }
    view.iter()
        .map(|entry| viewed(Some(entry)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// `, in <function>` of the place after access `after`, for each side that
/// knows its functions, in the sides' order.
fn place_in<'n>(
    sides: [Side<'_>; 2],
    names: &impl Fn(u32) -> Option<&'n str>,
    after: usize,
) -> String {
    sides
        .iter()
        .filter_map(|side| {
            side.functions.map(|functions| {
                format!(
                    ", in {}",
                    made_in(names, functions, nth_access(side.view, after))
                )
            })
        })
        .collect()
}

/// The time plane by place: each place where the sides differ, both sides.
fn times<'n>(
    out: &mut String,
    (first, second): (Side<'_>, Side<'_>),
    names: &impl Fn(u32) -> Option<&'n str>,
    parting: Option<planes::Parting>,
) -> bool {
    // A place is keyed by the accesses before it: past the access where
    // the sides part, a key names different code on each side.
    let (places, after_parting): (Vec<planes::Place>, Vec<planes::Place>) =
        planes::time_places(first.view, second.view)
            .into_iter()
            .partition(|place| parting.is_none_or(|parting| place.after <= parting.index));
    let not_compared = if after_parting.is_empty() {
        String::new()
    } else {
        format!(
            "; {} after the accesses part, not compared",
            after_parting.len()
        )
    };
    let differing: Vec<&planes::Place> = places.iter().filter(|place| !place.same()).collect();
    if differing.is_empty() {
        out.push_str(&format!(
            "  time     same ({} places{not_compared})\n",
            places.len()
        ));
        return true;
    }
    out.push_str(&format!(
        "  time     differs at {} of {} places{not_compared}\n",
        differing.len(),
        places.len()
    ));
    for place in differing {
        out.push_str(&format!(
            "    after access {:>3}{}\n      {:<6} {}\n      {:<6} {}\n",
            place.after,
            place_in([first, second], names, place.after),
            first.label,
            entries(&place.first),
            second.label,
            entries(&place.second)
        ));
    }
    false
}

/// Write the two planes of `first` and `second` to `out`, each side's
/// entries placed in its functions where it knows them, named by `names`;
/// [`Verdict::Same`] or [`Verdict::Differs`].
pub fn planes<'n>(
    out: &mut String,
    first: Side<'_>,
    second: Side<'_>,
    names: &impl Fn(u32) -> Option<&'n str>,
) -> Verdict {
    let parting = planes::first_parting(first.view, second.view);
    accesses(out, (first, second), names, parting);
    let same_time = times(out, (first, second), names, parting);
    if parting.is_some() || !same_time {
        Verdict::Differs
    } else {
        Verdict::Same
    }
}
