//! The report: each case's two ends, each plane's verdict with the first
//! place the sides part, and the time plane of both sides in full. It
//! shows our models' register accesses and nothing of the vendor's bytes.

use oer_analysis_journal_run::{
    planes::{Planed, Viewed},
    report::{self as planes_report, Side, Verdict, made_in},
    run,
};
use oer_analysis_riscv_execute::Stop;
use oer_portable_values_address_space::{Address, Image};

use crate::blocks::{self, Block, Border, Declaration, Item, Kind, Plane};
use crate::procedures::{Procedures, Tally, WritesParted};
use crate::{
    pbus_clear::Compared,
    registration::{self, Owner},
    span,
    standing::Standing,
};
use oer_portable_machine_model::{Access, EntryIndex};

#[cfg(test)]
mod tests;

/// A comparison's exit code: 0 same, 1 differs, 2 stopped, 3 nothing
/// compared.
pub const fn code(verdict: Verdict) -> u8 {
    match verdict {
        Verdict::Same => 0,
        Verdict::Differs => 1,
        Verdict::Stopped => 2,
        Verdict::NothingCompared => 3,
    }
}

/// Whether either side made an access: a comparison of two records with
/// none compares nothing.
fn any_access(ours: &[Viewed], vendor: &[Viewed]) -> bool {
    ours.iter()
        .chain(vendor)
        .any(|viewed| matches!(viewed.entry, Planed::Access(_)))
}

fn ends<'n>(
    out: &mut String,
    compared: &Compared,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
) -> bool {
    let ours = match &compared.ours {
        Ok((cleared, record)) => format!("{cleared:?}, record {record:?}"),
        Err(error) => format!("not run: {error:?}"),
    };
    let (vendor, ran) = vendor_end(&compared.vendor, names);
    out.push_str(&format!(
        "  ends     ours   {ours}\n           vendor {vendor}\n"
    ));
    ran && compared.ours.is_ok()
}

/// How the vendor's `run` ended, its functions named by `names`, and
/// whether it returned as the ABI asks.
fn vendor_end<'n>(
    run: &run::Run,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
) -> (String, bool) {
    match &run.ended {
        run::Ended::Returned { steps } => (
            format!("returned in {steps} steps, sp and s0-s11 as given"),
            true,
        ),
        run::Ended::Clobbered { steps, registers } => (
            format!("returned in {steps} steps with callee-saved registers changed: {registers:?}"),
            false,
        ),
        run::Ended::Stopped { pc, stop, steps } => {
            let mut text = format!(
                "stopped at {pc:#010x} in {} after {steps} steps: {stop:?}",
                made_in(names, &run.labels, EntryIndex::new(usize::MAX))
            );
            if let Some(address) = stopped_at(*stop) {
                let what = match registration::owner(address) {
                    Owner::InitData(offset) => format!("init_data + {offset:#x}"),
                    Owner::CalData(offset) => format!("cal_data + {offset:#x}"),
                    Owner::Outside(outside) => {
                        format!("`{outside}`, outside the library and the ROM")
                    }
                    Owner::Nothing => names(address).map_or_else(
                        || "nothing the run was given: no segment, no model".to_owned(),
                        |function| format!("in {function}"),
                    ),
                };
                text.push_str(&format!("; it read {address:#010x}: {what}"));
            }
            (text, false)
        }
        run::Ended::Unmade => ("not run: the sentinel lies in a segment".to_owned(), false),
    }
}

/// The line that names the library's `weak` functions a vendor's run called,
/// nothing where it called none: the vendor's firmware may link another
/// definition of each, which the run does not know.
pub fn weak<'n>(
    weak: &std::collections::BTreeSet<Address<Image>>,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
) -> String {
    if weak.is_empty() {
        return String::new();
    }
    let named: Vec<String> = weak
        .iter()
        .map(|&at| names(at).map_or_else(|| format!("{at:#010x}"), str::to_owned))
        .collect();
    format!(
        "  weak     the library's own ran, which a firmware may replace: {}\n",
        named.join(", ")
    )
}

/// A side's counts: its accesses, its places of time, and its waits'
/// samples, which are not compared.
fn counts(view: &[Viewed]) -> String {
    let accesses = view
        .iter()
        .filter(|viewed| matches!(viewed.entry, Planed::Access(_)))
        .count();
    let samples: u64 = view.iter().map(|viewed| u64::from(viewed.samples)).sum();
    format!(
        "{accesses} accesses, {} places of time, {samples} samples",
        view.len().saturating_sub(accesses)
    )
}

/// The holds of `tally`: each length with its count, and their sum.
fn holds(tally: &Tally) -> String {
    let each: Vec<String> = tally
        .holds
        .iter()
        .map(|(asked, count)| format!("{count}x{}", asked.as_micros()))
        .collect();
    format!("{} = {} us", each.join("+"), tally.held().as_micros())
}

/// The entry by procedure: each procedure's writes, our polls begun, each
/// side's reads and its reads of the words we poll, its waits and samples,
/// and its holds.
fn procedures<'n>(
    out: &mut String,
    split: &Procedures,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    vendor_functions: &[(EntryIndex, Address<Image>)],
) {
    let procedures = match split {
        Procedures::Split(procedures) => procedures,
        Procedures::WritesPart(parted) => {
            writes_part(out, parted, names, vendor_functions);
            return;
        }
    };
    out.push_str(
        "  procedures (each entry the procedure of the write after it; the starts the vendor's \
         calls from its parent)\n",
    );
    for procedure in procedures {
        let name = match procedure.called {
            None => "(before the first call)".to_owned(),
            Some(at) => names(at).map_or_else(|| format!("{at:#010x}"), str::to_owned),
        };
        let (ours, vendor) = (&procedure.ours, &procedure.vendor);
        out.push_str(&format!(
            "    {name}: writes {}/{}, polls ours {}, reads {}/{}, of the polled words {}/{}, \
             waits {}/{} samples {}/{}\n      holds ours   {}\n      holds vendor {}\n",
            ours.writes,
            vendor.writes,
            ours.polls,
            ours.reads,
            vendor.reads,
            ours.polled_word_reads,
            vendor.polled_word_reads,
            ours.waits,
            vendor.waits,
            ours.samples,
            vendor.samples,
            holds(ours),
            holds(vendor),
        ));
    }
}

/// Where the writes part: the write, the procedure the vendor's call began,
/// and each side's writes around it by record entry, the vendor's in their
/// functions.
fn writes_part<'n>(
    out: &mut String,
    parted: &WritesParted,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    vendor_functions: &[(EntryIndex, Address<Image>)],
) {
    let procedure = parted.called.map_or_else(
        || "before the first call".to_owned(),
        |at| names(at).map_or_else(|| format!("{at:#010x}"), str::to_owned),
    );
    out.push_str(&format!(
        "  procedures not split: the writes part at write {}, before a procedure's start, \
         in {procedure} (the vendor's call; ours by the same writes before it)\n",
        parted.at
    ));
    let write = |access: &Access| {
        format!(
            "write {}+{:#05x} = {:#010x}",
            access.region.name(),
            access.offset,
            access.value
        )
    };
    out.push_str("           ours writes around it:\n");
    for (entry, access) in &parted.ours {
        out.push_str(&format!(
            "             #{:<7} {}\n",
            entry.get(),
            write(access)
        ));
    }
    out.push_str("           vendor writes around it:\n");
    for (entry, access) in &parted.vendor {
        out.push_str(&format!(
            "             #{:<7} {}   in {}\n",
            entry.get(),
            write(access),
            made_in(names, vendor_functions, *entry)
        ));
    }
}

/// Write `compared`'s report to `out`, the vendor's functions named by
/// `names` (the function at a vendor's address), and give its verdict.
pub fn case<'n>(
    out: &mut String,
    compared: &Compared,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
) -> Judged {
    out.push_str(&format!(
        "case   baseband {:?}, PBUS idle {:?}\n",
        compared.case.baseband, compared.case.idle
    ));
    let ran = ends(out, compared, names);
    let planes = planes_report::access_plane(
        out,
        Side {
            label: "ours",
            view: &compared.ours_view,
            functions: None,
        },
        Side {
            label: "vendor",
            view: &compared.vendor_view,
            functions: Some(&compared.vendor.labels),
        },
        names,
    );
    let state = state(out, &compared.ours_state, &compared.vendor_state);
    let parted = parts(
        out,
        (&compared.ours_view, &compared.vendor_view),
        &[],
        names,
        &compared.vendor.labels,
    );
    let time_partings = time(
        out,
        (&compared.ours_view, &compared.vendor_view),
        &parted.of_accesses,
        names,
        &compared.vendor.labels,
    );
    let verdict = if !ran {
        Verdict::Stopped
    } else if !any_access(&compared.ours_view, &compared.vendor_view) {
        out.push_str("  nothing compared: neither side made an access\n");
        Verdict::NothingCompared
    } else if state.same() && !parted.any() && time_partings == 0 {
        planes
    } else {
        Verdict::Differs
    };
    Judged {
        verdict,
        counts: parted.counts(time_partings, state.count()),
    }
}

/// The accesses each side prints before and after a block.
const AROUND: usize = 3;
/// The accesses of a block each side prints at most.
const SHOWN: usize = 12;

fn access(access: &Access) -> String {
    let width = match access.width {
        oer_portable_machine_model::Width::Word => "word",
        oer_portable_machine_model::Width::Byte => "byte",
    };
    let direction = match access.direction {
        oer_portable_machine_model::Direction::Read => "read ",
        oer_portable_machine_model::Direction::Write => "write",
    };
    format!(
        "{direction} {width} {}+{:#05x} = {:#010x}",
        access.region.name(),
        access.offset,
        access.value
    )
}

/// Write every block where the two sides' accesses and writes part, the
/// vendor's procedures cut at its `calls`, each with its neighbourhood;
/// whether any part.
fn parts<'n>(
    out: &mut String,
    (ours_view, vendor_view): (&[Viewed], &[Viewed]),
    calls: &[(EntryIndex, Address<Image>)],
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    vendor_functions: &[(EntryIndex, Address<Image>)],
) -> Parted {
    let mut parted = Parted::default();
    for plane in [Plane::Accesses, Plane::Writes] {
        let (ours, vendor) = (
            blocks::items(ours_view, plane),
            blocks::items(vendor_view, plane),
        );
        let found = blocks::blocks(&ours, &vendor, calls);
        out.push_str(&format!(
            "  {:<8} {} (ours {}, vendor {}; the vendor's procedures: {})\n",
            plane.name(),
            match found.len() {
                0 => "the same".to_owned(),
                1 => "part in 1 block".to_owned(),
                count => format!("part in {count} blocks"),
            },
            ours.len(),
            vendor.len(),
            calls.len().saturating_add(1)
        ));
        for (number, block) in found.iter().enumerate() {
            block_text(
                out,
                number.saturating_add(1),
                block,
                (&ours, &vendor),
                names,
                vendor_functions,
            );
        }
        match plane {
            Plane::Accesses => parted.of_accesses = found,
            Plane::Writes => parted.write_blocks = found.len(),
        }
    }
    parted
}

/// The blocks [`parts`] found: the access plane's, and how many the
/// writes' plane has.
#[derive(Default)]
struct Parted {
    /// Every block of the access plane: the time plane is put by them.
    of_accesses: Vec<Block>,
    /// The write plane's blocks.
    write_blocks: usize,
}

impl Parted {
    /// Whether a plane parts in a block.
    const fn any(&self) -> bool {
        !self.of_accesses.is_empty() || self.write_blocks > 0
    }

    /// The comparison's counts, with its time's `time_partings` and the
    /// `state_parts`, the words and analog registers its state parts at.
    const fn counts(&self, time_partings: usize, state_parts: usize) -> Counts {
        Counts {
            access_blocks: self.of_accesses.len(),
            write_blocks: self.write_blocks,
            state_parts,
            time_partings,
        }
    }
}

/// Write each call of a pair's function in the vendor's run to `out`: whether
/// ours is what the pair expects there, and where not, the first step.
fn stood(out: &mut String, standing: &Standing) {
    for one in &standing.stood {
        let place = one.place.map_or_else(String::new, |before| {
            format!(", which ours makes {}", before.place)
        });
        let calls: Vec<String> = one
            .calls
            .iter()
            .map(|call| {
                format!(
                    "{} (#{} to #{})",
                    call.pair.name,
                    call.begins.get(),
                    call.ends.get()
                )
            })
            .collect();
        out.push_str(&format!(
            "  pair     {}{place}: ours {} (ours {} steps, vendor {})\n",
            calls.join(", "),
            if one.departs.is_none() {
                "as expected"
            } else {
                "is NOT as expected, and stays in the planes"
            },
            one.ours,
            one.vendor
        ));
        if let Some(departs) = &one.departs {
            let step = |step: &Option<crate::pairs::Step>| {
                step.map_or_else(|| "nothing more".to_owned(), |step| step.text())
            };
            out.push_str(&format!(
                "           at step {}: ours {}; expected {}\n",
                departs.at,
                step(&departs.ours),
                step(&departs.expected)
            ));
        }
    }
}

/// A comparison's counts: its blocks on each plane, the words its state
/// parts at and the places where its time parts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub access_blocks: usize,
    pub write_blocks: usize,
    /// The state's differences: the words and the analog registers either
    /// side changed whose values at the end differ.
    pub state_parts: usize,
    pub time_partings: usize,
}

impl Counts {
    /// These and `other` added: a comparison of several cases.
    pub const fn and(self, other: Self) -> Self {
        Self {
            access_blocks: self.access_blocks.saturating_add(other.access_blocks),
            write_blocks: self.write_blocks.saturating_add(other.write_blocks),
            state_parts: self.state_parts.saturating_add(other.state_parts),
            time_partings: self.time_partings.saturating_add(other.time_partings),
        }
    }
}

/// A comparison's verdict with its counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Judged {
    pub verdict: Verdict,
    pub counts: Counts,
}

/// Write the time plane of `ours_view` and `vendor_view` to `out`, put by
/// the access plane's `blocks` ([`crate::time`]): the places compared and
/// each parting, with the vendor's function there; each parted block's
/// places, not compared. The number of its partings.
fn time<'n>(
    out: &mut String,
    (ours_view, vendor_view): (&[Viewed], &[Viewed]),
    blocks: &[Block],
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    vendor_functions: &[(EntryIndex, Address<Image>)],
) -> usize {
    let (ours, vendor) = (
        blocks::items(ours_view, Plane::Accesses),
        blocks::items(vendor_view, Plane::Accesses),
    );
    let compared = crate::time::compare((ours_view, vendor_view), ours.len(), blocks);
    let in_blocks = if compared.in_blocks.is_empty() {
        String::new()
    } else {
        let (ours_in, vendor_in) =
            compared
                .in_blocks
                .iter()
                .fold((0_usize, 0_usize), |sum, one| {
                    (
                        sum.0.saturating_add(one.ours),
                        sum.1.saturating_add(one.vendor),
                    )
                });
        format!(
            "; in {} parted blocks, with them, not compared: ours {ours_in}, vendor {vendor_in}",
            compared.in_blocks.len()
        )
    };
    out.push_str(&format!(
        "  time     {} ({} places compared{in_blocks})\n",
        match compared.partings.len() {
            0 => "the same".to_owned(),
            1 => "part at 1 place".to_owned(),
            count => format!("part at {count} places"),
        },
        compared.compared
    ));
    let entries = |view: &[Viewed]| {
        if view.is_empty() {
            "nothing".to_owned()
        } else {
            view.iter()
                .map(|entry| planes_report::viewed(Some(entry)))
                .collect::<Vec<_>>()
                .join("; ")
        }
    };
    for parting in &compared.partings {
        // The vendor's function: of its first entry there, or of the
        // access before the place.
        let at = parting.vendor.first().map(|entry| entry.at).or_else(|| {
            parting
                .vendor_after
                .checked_sub(1)
                .and_then(|index| vendor.get(index))
                .map(|(entry, _)| *entry)
        });
        out.push_str(&format!(
            "    after access {} (the vendor's {}){}\n      ours   {}\n      vendor {}\n",
            parting.ours_after,
            parting.vendor_after,
            at.map_or_else(String::new, |at| format!(
                ", in {}",
                made_in(names, vendor_functions, at)
            )),
            entries(&parting.ours),
            entries(&parting.vendor),
        ));
    }
    for one in &compared.in_blocks {
        out.push_str(&format!(
            "    in block {}: ours {} places, vendor {}\n",
            one.number, one.ours, one.vendor
        ));
    }
    compared.partings.len()
}

/// What the declarations' marks explain, found on the plane of every
/// access: each block they explain whole ([`blocks::declared`]), and the
/// marks of ours that admitted nothing. The admitted accesses leave their
/// side's view before the planes are compared.
pub struct Declared {
    /// Each admission, with the plane whose block it explains.
    pub admitted: Vec<(Plane, blocks::Admitted)>,
    /// Each mark no block's admission used.
    pub unused: Vec<blocks::Marked>,
}

impl Declared {
    /// What `marks` declare of the two views, the vendor's cut at its
    /// `calls` and its accesses' functions named through `functions` and
    /// `names`: an access of the vendor's is made in a function where the
    /// code that made it lies in it, or it lies in the procedure (`calls`)
    /// the function names.
    pub fn of<'n>(
        (ours_view, vendor_view): (&[Viewed], &[Viewed]),
        (calls, marks): (&[(EntryIndex, Address<Image>)], &[blocks::Marked]),
        names: &impl Fn(Address<Image>) -> Option<&'n str>,
        functions: &[(EntryIndex, Address<Image>)],
    ) -> Self {
        let last_before = |list: &[(EntryIndex, Address<Image>)], entry: EntryIndex| {
            let after = list.partition_point(|(start, _)| *start <= entry);
            after
                .checked_sub(1)
                .and_then(|at| list.get(at))
                .and_then(|(_, address)| names(*address))
        };
        let made_in = |entry: EntryIndex, function: &str| {
            last_before(functions, entry) == Some(function)
                || last_before(calls, entry) == Some(function)
        };
        // The plane of every access first; a block of writes whose
        // accesses' block other accesses part is explained on its own,
        // by the marks the first left.
        let mut admitted: Vec<(Plane, blocks::Admitted)> = Vec::new();
        for plane in [Plane::Accesses, Plane::Writes] {
            let left: Vec<blocks::Marked> = marks
                .iter()
                .filter(|mark| !admitted.iter().any(|(_, one)| one.mark == **mark))
                .copied()
                .collect();
            let declared_so_far = Self {
                admitted: admitted.clone(),
                unused: Vec::new(),
            };

            let (ours, vendor) = (
                blocks::items(&declared_so_far.view(ours_view, true), plane),
                blocks::items(&declared_so_far.view(vendor_view, false), plane),
            );
            for block in blocks::blocks(&ours, &vendor, calls) {
                if let Some(found) =
                    blocks::declared(&block, (&ours, &vendor), (&left, plane), made_in)
                {
                    admitted.extend(found.into_iter().map(|one| (plane, one)));
                } else {
                    // The block stays a parting: no departure's marks
                    // explain it.
                }
            }
        }
        let unused = marks
            .iter()
            .filter(|mark| !admitted.iter().any(|(_, one)| one.mark == **mark))
            .copied()
            .collect();
        Self { admitted, unused }
    }

    /// `view` of ours (`ours`) or of the vendor's without what the
    /// declarations admitted of that side: an admission on the plane of
    /// every access, its entries from its first access to its last, its
    /// time between them included; one on the plane of writes, its writes.
    pub fn view(&self, view: &[Viewed], ours: bool) -> Vec<Viewed> {
        let ranges: Vec<(EntryIndex, EntryIndex)> = self
            .admitted
            .iter()
            .flat_map(|(plane, one)| {
                let entries = if ours { &one.ours } else { &one.vendor };
                match plane {
                    Plane::Accesses => entries
                        .first()
                        .zip(entries.last())
                        .map(|(first, last)| (*first, *last))
                        .into_iter()
                        .collect::<Vec<_>>(),
                    Plane::Writes => entries.iter().map(|entry| (*entry, *entry)).collect(),
                }
            })
            .collect();
        view.iter()
            .filter(|viewed| {
                !ranges
                    .iter()
                    .any(|(first, last)| (*first..=*last).contains(&viewed.at))
            })
            .cloned()
            .collect()
    }

    /// Write the declarations to `out`; whether a mark of ours admitted
    /// nothing, which keeps the comparison from the same.
    fn report(&self, out: &mut String) -> bool {
        let mut departed: std::collections::BTreeMap<&str, (usize, usize, usize)> =
            std::collections::BTreeMap::new();
        let mut overridden: std::collections::BTreeMap<(&str, &str), (usize, usize)> =
            std::collections::BTreeMap::new();
        for (_, one) in &self.admitted {
            match one.mark.declaration {
                Declaration::Departed(departure) => {
                    let count = departed.entry(departure.vendor_function).or_default();
                    *count = (
                        count.0.saturating_add(1),
                        count.1.saturating_add(one.vendor.len()),
                        count.2.saturating_add(one.ours.len()),
                    );
                }
                Declaration::Overridden(declared) => {
                    let count = overridden
                        .entry((declared.function, declared.replaced_by))
                        .or_default();
                    *count = (
                        count.0.saturating_add(1),
                        count.1.saturating_add(one.ours.len()),
                    );
                }
            }
        }
        for (function, (marks, vendor, ours)) in &departed {
            out.push_str(&format!(
                "  departed: ours departs from the vendor's {function} at {marks} marks, the owner's word given (the vendor's {vendor} accesses and ours {ours}, not compared)\n"
            ));
        }
        for ((function, replaced_by), (calls, accesses)) in &overridden {
            out.push_str(&format!(
                "  overridden: the vendor's model runs libphy's weak {function}, ours {replaced_by}: at {calls} calls ours made {accesses} accesses, not compared\n"
            ));
        }
        let mut unused_departed = false;
        for mark in &self.unused {
            match mark.declaration {
                Declaration::Departed(departure) => {
                    unused_departed = true;
                    out.push_str(&format!(
                        "  departed and not admitted: our mark at #{} names the vendor's {}, and no block it stands in is explained whole by the marks\n",
                        mark.at.get(),
                        departure.vendor_function
                    ));
                }
                // The replacement may find its work done and make no
                // access: the call explains nothing, and nothing parts.
                Declaration::Overridden(declared) => out.push_str(&format!(
                    "  overridden: the vendor's call of {} at #{} admits no access of ours\n",
                    declared.function,
                    mark.at.get()
                )),
            }
        }
        unused_departed
    }
}

/// One block: where it lies, its counts and kind, how its border after it
/// was found, and each side's accesses in it with those around it.
fn block_text<'n>(
    out: &mut String,
    number: usize,
    block: &Block,
    (ours, vendor): (&[Item], &[Item]),
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
    vendor_functions: &[(EntryIndex, Address<Image>)],
) {
    let procedure = |called: &Option<Address<Image>>| {
        called.map_or_else(
            || "the entry before any call".to_owned(),
            |at| names(at).map_or_else(|| format!("{at:#010x}"), str::to_owned),
        )
    };
    let kind = match block.kind {
        Kind::OursOnly => "ours only".to_owned(),
        Kind::VendorOnly => "the vendor's only".to_owned(),
        Kind::Values(count) => format!("the same words, {count} values differ"),
        Kind::Order => "the same accesses in another order".to_owned(),
        Kind::Other => "other accesses".to_owned(),
    };
    let border = match block.border {
        Border::Opening => "the next procedure found by its opening",
        Border::NotFound => "no later procedure's opening found: to the end",
    };
    out.push_str(&format!(
        "    block {number}, in {}: {kind}; ours {}, vendor {}; {border}\n",
        block
            .procedures
            .iter()
            .map(procedure)
            .collect::<Vec<_>>()
            .join(", "),
        block.ours.len(),
        block.vendor.len()
    ));
    let side = |out: &mut String,
                label: &str,
                items: &[Item],
                range: &std::ops::Range<usize>,
                functions: Option<&[(EntryIndex, Address<Image>)]>| {
        out.push_str(&format!("      {label}:\n"));
        let before = range.start.saturating_sub(AROUND)..range.start;
        let after = range.end..range.end.saturating_add(AROUND).min(items.len());
        let inside = range.start..range.end.min(range.start.saturating_add(SHOWN));
        let line = |out: &mut String, mark: &str, index: usize| {
            if let Some((entry, item)) = items.get(index) {
                let place = functions.map_or_else(String::new, |functions| {
                    format!("   in {}", made_in(names, functions, *entry))
                });
                out.push_str(&format!(
                    "        {mark} #{:<7} {}{place}\n",
                    entry.get(),
                    access(item)
                ));
            }
        };
        for index in before {
            line(out, " ", index);
        }
        for index in inside {
            line(out, "|", index);
        }
        if range.len() > SHOWN {
            out.push_str(&format!(
                "        | … {} more\n",
                range.len().saturating_sub(SHOWN)
            ));
        }
        for index in after {
            line(out, " ", index);
        }
    };
    side(out, "ours", ours, &block.ours, None);
    side(out, "vendor", vendor, &block.vendor, Some(vendor_functions));
}

/// The address a stop names, where it names one.
const fn stopped_at(stop: Stop) -> Option<Address<Image>> {
    match stop {
        Stop::Unmapped { address, .. }
        | Stop::Misaligned { address, .. }
        | Stop::ReadOnly { address }
        | Stop::NotCode { address }
        | Stop::UnwrittenStack { address }
        | Stop::AtomicOnBus { address }
        | Stop::BusRefused { address, .. } => Some(address),
        Stop::Undecoded { .. }
        | Stop::Trap(_)
        | Stop::TrapReturn(_)
        | Stop::Wfi
        | Stop::NoCsr { .. }
        | Stop::UnsetRegister { .. }
        | Stop::UnsetFloat { .. }
        | Stop::FloatOperation { .. }
        | Stop::Rounding { .. }
        | Stop::ReservedRounding { .. }
        | Stop::Budget => None,
    }
}

/// Write the two sides of a registration, or of a second entry after it,
/// to `out`, the vendor's functions named by `names`, and give its
/// verdict.
pub fn registration<'n>(
    out: &mut String,
    compared: &registration::Compared,
    names: &impl Fn(Address<Image>) -> Option<&'n str>,
) -> Judged {
    let (ours, ours_ran) = match &compared.ours {
        Ok(Some(Ok(returned))) => (format!("returned {returned}"), true),
        Ok(Some(Err(failed))) => (format!("failed: {failed:?}"), false),
        Ok(None) => (
            format!("did not end within {} polls", registration::POLLS),
            false,
        ),
        Err(error) => (format!("not run: {error:?}"), false),
    };
    let (vendor, vendor_ran) = vendor_end(&compared.vendor, names);
    out.push_str(&format!(
        "  ends     ours   {ours}\n           vendor {vendor}\n  counts   ours   {}\n           vendor {}\n",
        counts(&compared.ours_view),
        counts(&compared.vendor_view),
    ));
    out.push_str(&weak(&compared.vendor.weak, names));
    // Outside the spans, where the case names them, the planes are
    // compared as before; inside them, not at all.
    let outside = compared.spans.as_ref().map(|spans| {
        (
            spans.outside(&compared.ours_view, |pair| &pair.ours),
            spans.outside(&compared.vendor_view, |pair| &pair.vendor),
        )
    });
    let (ours_view, vendor_view) = outside.as_ref().map_or(
        (
            compared.ours_view.as_slice(),
            compared.vendor_view.as_slice(),
        ),
        |(ours, vendor)| (ours.as_slice(), vendor.as_slice()),
    );
    // What the declarations admit leaves its side's view before anything
    // is compared.
    let declared = Declared::of(
        (ours_view, vendor_view),
        (&compared.vendor_calls, &compared.marks),
        names,
        &compared.vendor.labels,
    );
    let (ours_kept, vendor_kept) = (
        declared.view(ours_view, true),
        declared.view(vendor_view, false),
    );
    let (ours_view, vendor_view) = (ours_kept.as_slice(), vendor_kept.as_slice());
    let unused_declaration = declared.report(out);
    // Each pair's call is compared with what the pair expects; where ours is
    // that, it leaves the views.
    let mut standing = Standing::of(
        (ours_view, &compared.ours_bus),
        (vendor_view, &compared.vendor_bus),
        &compared.vendor_calls,
        &compared.vendor_paired,
    );
    // And each whose operation ours makes before the compared part, with what ours made there.
    standing.stood.extend(Standing::made_before(
        &compared.ours_before,
        &compared.vendor_paired,
        |call| {
            compared
                .vendor_view
                .iter()
                .filter(|viewed| call.holds(viewed.at))
                .filter_map(|viewed| compared.vendor_bus.step(viewed))
                .collect()
        },
    ));
    stood(out, &standing);
    let (ours_view, vendor_view) = (standing.ours.as_slice(), standing.vendor.as_slice());
    // The first parting is printed; the verdict is the blocks'.
    let _first_parting = planes_report::access_plane(
        out,
        Side {
            label: "ours",
            view: ours_view,
            functions: None,
        },
        Side {
            label: "vendor",
            view: vendor_view,
            functions: Some(&compared.vendor.labels),
        },
        names,
    );
    let same_spans = compared
        .spans
        .as_ref()
        .is_none_or(|compared| spans(out, compared));
    let state = state(out, &compared.ours_state, &compared.vendor_state);
    let parted = parts(
        out,
        (ours_view, vendor_view),
        &compared.vendor_calls,
        names,
        &compared.vendor.labels,
    );
    let time_partings = time(
        out,
        (ours_view, vendor_view),
        &parted.of_accesses,
        names,
        &compared.vendor.labels,
    );
    if let Some(split) = &compared.procedures {
        procedures(out, split, names, &compared.vendor.labels);
    }
    let verdict = if !(ours_ran && vendor_ran) {
        Verdict::Stopped
    } else if !any_access(&compared.ours_view, &compared.vendor_view) {
        out.push_str("  nothing compared: neither side made an access\n");
        Verdict::NothingCompared
    } else if state.same()
        && same_spans
        && !parted.any()
        && time_partings == 0
        && !unused_declaration
        && standing.departures() == 0
    {
        Verdict::Same
    } else {
        Verdict::Differs
    };
    Judged {
        verdict,
        counts: parted.counts(time_partings, state.count()),
    }
}

/// A span's counts.
fn span_counts(counts: &span::Counts) -> String {
    format!(
        "{} writes, {} reads, {} waits ({} samples), {} holds",
        counts.writes, counts.reads, counts.waits, counts.samples, counts.holds
    )
}

/// Write each span pair to `out`: both sides' counts and how their states
/// at its end compare, every word that parts them named; or that the
/// counts of spans differ. Whether every pair's state is the same.
fn spans(out: &mut String, spans: &span::Spans) -> bool {
    let pairs = match spans {
        span::Spans::Paired(pairs) => pairs,
        span::Spans::Unpaired { ours, vendor } => {
            out.push_str(&format!(
                "  spans    {} unpaired: ours {ours}, vendor {vendor}; the planes compared whole\n",
                span::NAME
            ));
            return false;
        }
    };
    let value = |word: Option<u32>| {
        word.map_or_else(|| "not written".to_owned(), |word| format!("{word:#010x}"))
    };
    for (index, pair) in pairs.iter().enumerate() {
        out.push_str(&format!(
            "  span     {} = {}, call {} of {}:\n           ours   {}\n           vendor {}\n",
            span::NAME,
            span::FUNCTION,
            index.saturating_add(1),
            pairs.len(),
            span_counts(&pair.ours.counts),
            span_counts(&pair.vendor.counts),
        ));
        let (analog_parted, analog) = match &pair.analog {
            span::AnalogEnd::Compared { changed, parted } => (
                parted.len().to_string(),
                format!("{changed} analog registers changed"),
            ),
            span::AnalogEnd::Missing => (
                "all".to_owned(),
                "analog registers not taken at both edges".to_owned(),
            ),
        };
        if pair.same() {
            out.push_str(&format!(
                "           state at its end: same ({} words written, {analog})\n",
                pair.words
            ));
            continue;
        }
        out.push_str(&format!(
            "           state at its end: parts at {} of {} words written and {analog_parted} of {analog}\n",
            pair.parted.len(),
            pair.words
        ));
        for parted in &pair.parted {
            out.push_str(&format!(
                "             {}+{:#05x}: ours {}, vendor {}\n",
                parted.region.name(),
                parted.offset,
                value(parted.ours),
                value(parted.vendor)
            ));
        }
        if let span::AnalogEnd::Compared { parted, .. } = &pair.analog {
            for parted in parted {
                let byte = |byte: Option<u8>| {
                    byte.map_or_else(|| "not written".to_owned(), |byte| format!("{byte:#04x}"))
                };
                out.push_str(&format!(
                    "             analog {:?}: ours {}, vendor {}\n",
                    parted.address,
                    byte(parted.ours),
                    byte(parted.vendor)
                ));
            }
        }
    }
    let same = spans.same();
    out.push_str(&format!(
        "  spans    {} compared by state, {}\n",
        pairs.len(),
        if same { "all the same" } else { "some differ" }
    ));
    same
}

/// Write how the two sides' states compare to `out`: each word and each
/// analog register that either side changed between its entry's start and
/// its end, by its value at the end, the first difference of each kind
/// named; where they part. What neither entry changed (the state each
/// inherited) is not compared.
fn state(
    out: &mut String,
    (ours_start, ours): &(registration::State, registration::State),
    (vendor_start, vendor): &(registration::State, registration::State),
) -> StateParts {
    let word = |state: &registration::State, memory: usize, index: usize| {
        state
            .memories
            .get(memory)
            .and_then(|(_, words)| words.get(index))
            .copied()
    };
    let mut changed = 0_usize;
    let mut words = Vec::new();
    for (memory, (region, end)) in ours.memories.iter().enumerate() {
        for index in 0..end.len() {
            let ours_end = word(ours, memory, index);
            let vendor_end = word(vendor, memory, index);
            if ours_end == word(ours_start, memory, index)
                && vendor_end == word(vendor_start, memory, index)
            {
                continue;
            }
            changed = changed.saturating_add(1);
            if ours_end != vendor_end {
                words.push((region.name(), index.saturating_mul(4), ours_end, vendor_end));
            }
        }
    }
    let byte = |state: &registration::State, address| {
        state
            .analog
            .iter()
            .find(|&&(at, _)| at == address)
            .map(|&(_, byte)| byte)
    };
    let addresses: std::collections::BTreeSet<_> = ours
        .analog
        .iter()
        .chain(&vendor.analog)
        .map(|&(address, _)| address)
        .filter(|&address| {
            byte(ours, address) != byte(ours_start, address)
                || byte(vendor, address) != byte(vendor_start, address)
        })
        .collect();
    let analog: Vec<_> = addresses
        .iter()
        .filter_map(|&address| {
            let (one, other) = (byte(ours, address), byte(vendor, address));
            (one != other).then_some((address, one, other))
        })
        .collect();
    if words.is_empty() && analog.is_empty() {
        out.push_str(&format!(
            "  state    same ({changed} words and {} analog registers changed)\n",
            addresses.len()
        ));
        return StateParts {
            words: 0,
            analog: 0,
        };
    }
    out.push_str(&format!(
        "  state    differs at {} of {changed} words and {} of {} analog registers changed\n",
        words.len(),
        analog.len(),
        addresses.len()
    ));
    if let Some((region, offset, one, other)) = words.first() {
        let value = |word: &Option<u32>| {
            word.map_or_else(|| "none".to_owned(), |word| format!("{word:#010x}"))
        };
        out.push_str(&format!(
            "           first word {region}+{offset:#05x}: ours {}, vendor {}\n",
            value(one),
            value(other)
        ));
    }
    if let Some((address, one, other)) = analog.first() {
        out.push_str(&format!(
            "           first analog register {address:?}: ours {one:?}, vendor {other:?}\n"
        ));
    }
    StateParts {
        words: words.len(),
        analog: analog.len(),
    }
}

/// Where two states part: the words and the analog registers changed
/// whose values at the end differ.
#[derive(Clone, Copy)]
struct StateParts {
    words: usize,
    analog: usize,
}

impl StateParts {
    /// Whether the states are the same.
    const fn same(self) -> bool {
        self.words == 0 && self.analog == 0
    }

    /// The differences, words and analog registers together: the table's
    /// count.
    const fn count(self) -> usize {
        self.words.saturating_add(self.analog)
    }
}
