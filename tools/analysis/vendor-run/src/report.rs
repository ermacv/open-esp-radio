//! The report: each case's two ends, each plane's verdict with the first
//! place the sides part, and the time plane of both sides in full. It
//! shows our models' register accesses and nothing of the vendor's bytes.

use oer_tools_test_journal::{Access, Direction, Width};

use crate::{
    pbus_clear::Compared,
    planes::{self, Ended, Parting, Planed, Time, Viewed},
    rom::Rom,
    vendor,
};

#[cfg(test)]
mod tests;

/// What names the function at a vendor's address: the ROM.
pub trait Names {
    fn name_at(&self, pc: u32) -> Option<&str>;
}

impl Names for Rom {
    fn name_at(&self, pc: u32) -> Option<&str> {
        self.function_at(pc).map(|function| function.name.as_str())
    }
}

/// A case's verdict, for the exit code.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub enum Verdict {
    /// Both planes the same.
    Same,
    /// A plane differs.
    Differs,
    /// A side did not run to its end.
    Stopped,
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

/// The vendor's function in force at record entry `at`.
fn label(names: &impl Names, labels: &[(usize, u32)], at: usize) -> String {
    labels
        .iter()
        .take_while(|(from, _)| *from <= at)
        .last()
        .map_or_else(
            || "(before its first access)".to_owned(),
            |&(_, pc)| {
                names
                    .name_at(pc)
                    .map_or_else(|| format!("{pc:#010x}"), str::to_owned)
            },
        )
}

fn accesses(out: &mut String, compared: &Compared, names: &impl Names, parting: Option<Parting>) {
    let count = |view: &[Viewed]| view.iter().filter(|v| planes::of_accesses(v)).count();
    let (ours, vendor) = (count(&compared.ours_view), count(&compared.vendor_view));
    match parting {
        None => out.push_str(&format!("  accesses same ({ours} entries)\n")),
        Some(parting) => {
            out.push_str(&format!(
                "  accesses differ at {} (ours {ours} entries, vendor {vendor})\n",
                parting.index
            ));
            out.push_str(&format!(
                "           ours   {}\n",
                viewed(parting.ours.as_ref())
            ));
            out.push_str(&format!(
                "           vendor {}{}\n",
                viewed(parting.vendor.as_ref()),
                parting.vendor.map_or_else(String::new, |vendor| format!(
                    "   in {}",
                    label(names, &compared.vendor.labels, vendor.at)
                ))
            ));
        }
    }
}

/// The record index of the vendor's access `n` (counted from 1), or of its
/// first entry: where a place of the time plane lies in its functions.
fn vendor_at(view: &[Viewed], after: usize) -> usize {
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

/// The time plane by place: each place where the sides differ, both sides.
fn times(out: &mut String, compared: &Compared, names: &impl Names) -> bool {
    let places = planes::time_places(&compared.ours_view, &compared.vendor_view);
    let differing: Vec<&planes::Place> = places.iter().filter(|place| !place.same()).collect();
    if differing.is_empty() {
        out.push_str(&format!("  time     same ({} places)\n", places.len()));
        return true;
    }
    out.push_str(&format!(
        "  time     differs at {} of {} places\n",
        differing.len(),
        places.len()
    ));
    for place in differing {
        out.push_str(&format!(
            "    after access {:>3}, in {}\n      ours   {}\n      vendor {}\n",
            place.after,
            label(
                names,
                &compared.vendor.labels,
                vendor_at(&compared.vendor_view, place.after)
            ),
            entries(&place.ours),
            entries(&place.vendor)
        ));
    }
    false
}

fn ends(out: &mut String, compared: &Compared, names: &impl Names) -> bool {
    let ours = match &compared.ours {
        Ok((cleared, record)) => format!("{cleared:?}, record {record:?}"),
        Err(error) => format!("not run: {error:?}"),
    };
    let (vendor, ran) = match &compared.vendor.ended {
        vendor::Ended::Returned { steps } => (
            format!("returned in {steps} steps, sp and s0-s11 as given"),
            true,
        ),
        vendor::Ended::Clobbered { steps, registers } => (
            format!("returned in {steps} steps with callee-saved registers changed: {registers:?}"),
            false,
        ),
        vendor::Ended::Stopped { pc, stop, steps } => (
            format!(
                "stopped at {pc:#010x} in {} after {steps} steps: {stop:?}",
                label(names, &compared.vendor.labels, usize::MAX)
            ),
            false,
        ),
        vendor::Ended::Unmade => ("not run: the sentinel lies in a segment".to_owned(), false),
    };
    out.push_str(&format!(
        "  ends     ours   {ours}\n           vendor {vendor}\n"
    ));
    ran && compared.ours.is_ok()
}

/// Write `compared`'s report to `out`, the vendor's functions named by
/// `names`, and give its verdict.
pub fn case(out: &mut String, compared: &Compared, names: &impl Names) -> Verdict {
    out.push_str(&format!(
        "case   baseband {:?}, PBUS idle {:?}\n",
        compared.case.baseband, compared.case.idle
    ));
    let ran = ends(out, compared, names);
    let parting = planes::first_parting(&compared.ours_view, &compared.vendor_view);
    accesses(out, compared, names, parting);
    let same_time = times(out, compared, names);
    if !ran {
        Verdict::Stopped
    } else if parting.is_some() || !same_time {
        Verdict::Differs
    } else {
        Verdict::Same
    }
}
