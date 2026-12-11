//! The report: each case's two ends, each plane's verdict with the first
//! place the sides part, and the time plane of both sides in full. It
//! shows our models' register accesses and nothing of the vendor's bytes.

use oer_tools_analysis_journal_run::{
    planes::{Planed, Viewed},
    report::{self as planes_report, Side, Verdict, made_in},
    run,
};
use oer_tools_analysis_riscv_execute::Stop;

use crate::{
    pbus_clear::Compared,
    registration::{self, Owner},
};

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
    if ran { planes } else { Verdict::Stopped }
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
    if ours_ran && vendor_ran {
        planes
    } else {
        Verdict::Stopped
    }
}
