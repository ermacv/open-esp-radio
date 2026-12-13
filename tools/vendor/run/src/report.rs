//! The report: each case's two ends, each plane's verdict with the first
//! place the sides part, and the time plane of both sides in full. It
//! shows our models' register accesses and nothing of the vendor's bytes.

use oer_tools_analysis_journal_run::{
    planes::{Planed, Viewed},
    report::{self as planes_report, Side, Verdict, made_in},
    run,
};
use oer_tools_analysis_riscv_execute::Stop;

use crate::procedures::{Procedures, Tally, WritesParted};
use crate::{
    pbus_clear::Compared,
    registration::{self, Owner},
    span,
};
use oer_tools_test_journal::Access;

#[cfg(test)]
mod tests;

/// A comparison's exit code: 0 same, 1 differs, 2 stopped.
pub const fn code(verdict: Verdict) -> u8 {
    match verdict {
        Verdict::Same => 0,
        Verdict::Differs => 1,
        Verdict::Stopped => 2,
    }
}

fn ends<'n>(
    out: &mut String,
    compared: &Compared,
    names: &impl Fn(u32) -> Option<&'n str>,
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
fn vendor_end<'n>(run: &run::Run, names: &impl Fn(u32) -> Option<&'n str>) -> (String, bool) {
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
                made_in(names, &run.labels, usize::MAX)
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
        .map(|(micros, count)| format!("{count}x{micros}"))
        .collect();
    format!("{} = {} us", each.join("+"), tally.held())
}

/// The entry by procedure: each procedure's writes, our polls begun, each
/// side's reads and its reads of the words we poll, its waits and samples,
/// and its holds.
fn procedures<'n>(
    out: &mut String,
    split: &Procedures,
    names: &impl Fn(u32) -> Option<&'n str>,
    vendor_functions: &[(usize, u32)],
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
    names: &impl Fn(u32) -> Option<&'n str>,
    vendor_functions: &[(usize, u32)],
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
        out.push_str(&format!("             #{entry:<7} {}\n", write(access)));
    }
    out.push_str("           vendor writes around it:\n");
    for (entry, access) in &parted.vendor {
        out.push_str(&format!(
            "             #{entry:<7} {}   in {}\n",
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
    names: &impl Fn(u32) -> Option<&'n str>,
) -> Verdict {
    out.push_str(&format!(
        "case   baseband {:?}, PBUS idle {:?}\n",
        compared.case.baseband, compared.case.idle
    ));
    let ran = ends(out, compared, names);
    let planes = planes_report::planes(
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
    let same_state = state(out, &compared.ours_state, &compared.vendor_state);
    if !ran {
        Verdict::Stopped
    } else if same_state {
        planes
    } else {
        Verdict::Differs
    }
}

/// The address a stop names, where it names one.
const fn stopped_at(stop: Stop) -> Option<u32> {
    match stop {
        Stop::Unmapped { address, .. }
        | Stop::Misaligned { address, .. }
        | Stop::ReadOnly { address }
        | Stop::NotCode { address }
        | Stop::UnwrittenStack { address }
        | Stop::BusRefused { address, .. } => Some(address),
        Stop::Undecoded { .. }
        | Stop::Trap(_)
        | Stop::TrapReturn(_)
        | Stop::Wfi
        | Stop::UnsetRegister { .. }
        | Stop::Budget => None,
    }
}

/// Write the two sides of a registration, or of a second entry after it,
/// to `out`, the vendor's functions named by `names`, and give its
/// verdict.
pub fn registration<'n>(
    out: &mut String,
    compared: &registration::Compared,
    names: &impl Fn(u32) -> Option<&'n str>,
) -> Verdict {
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
    let planes = planes_report::planes(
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
    let same_state = state(out, &compared.ours_state, &compared.vendor_state);
    if let Some(split) = &compared.procedures {
        procedures(out, split, names, &compared.vendor.labels);
    }
    if !(ours_ran && vendor_ran) {
        Verdict::Stopped
    } else if same_state && same_spans {
        planes
    } else {
        Verdict::Differs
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
/// named; whether they are the same. What neither entry changed (the
/// state each inherited) is not compared.
fn state(
    out: &mut String,
    (ours_start, ours): &(registration::State, registration::State),
    (vendor_start, vendor): &(registration::State, registration::State),
) -> bool {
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
        return true;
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
    false
}
