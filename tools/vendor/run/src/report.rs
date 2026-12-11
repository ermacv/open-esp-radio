//! The report: each case's two ends, each plane's verdict with the first
//! place the sides part, and the time plane of both sides in full. It
//! shows our models' register accesses and nothing of the vendor's bytes.

use oer_tools_analysis_journal_run::{
    report::{self as planes_report, Side, Verdict, made_in},
    run,
};
use oer_tools_analysis_riscv_execute::Stop;

use crate::{
    pbus_clear::Compared,
    registration::{self, Ending, Owner},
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
    let (vendor, ran) = match &compared.vendor.ended {
        run::Ended::Returned { steps } => (
            format!("returned in {steps} steps, sp and s0-s11 as given"),
            true,
        ),
        run::Ended::Clobbered { steps, registers } => (
            format!("returned in {steps} steps with callee-saved registers changed: {registers:?}"),
            false,
        ),
        run::Ended::Stopped { pc, stop, steps } => (
            format!(
                "stopped at {pc:#010x} in {} after {steps} steps: {stop:?}",
                made_in(names, &compared.vendor.labels, usize::MAX)
            ),
            false,
        ),
        run::Ended::Unmade => ("not run: the sentinel lies in a segment".to_owned(), false),
    };
    out.push_str(&format!(
        "  ends     ours   {ours}\n           vendor {vendor}\n"
    ));
    ran && compared.ours.is_ok()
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

/// Write the registration's run to `out`, its functions named by
/// `names`: how it ended, the function it was in, and what the address
/// of its stop is; how the run ended. A stop is this comparison's result.
pub fn registration<'n>(
    out: &mut String,
    ran: &registration::Ran,
    names: &impl Fn(u32) -> Option<&'n str>,
) -> Ending {
    let name = |pc: u32| names(pc).map_or_else(|| format!("{pc:#010x}"), str::to_owned);
    out.push_str(&format!(
        "  models {} accesses on the journal, the last made in {}; {} delays, {} µs in all; {} samples of a wait\n",
        ran.accesses,
        made_in(names, &ran.run.labels, usize::MAX),
        ran.delays.len(),
        ran.delays.iter().map(|&micros| u64::from(micros)).sum::<u64>(),
        ran.samples,
    ));
    match &ran.run.ended {
        run::Ended::Returned { steps } => {
            out.push_str(&format!(
                "  ends   returned in {steps} steps, sp and s0-s11 as given\n"
            ));
            Ending::Returned
        }
        run::Ended::Clobbered { steps, registers } => {
            out.push_str(&format!(
                "  ends   returned in {steps} steps with callee-saved registers changed: {registers:?}\n"
            ));
            Ending::Clobbered
        }
        run::Ended::Stopped { pc, stop, steps } => {
            out.push_str(&format!(
                "  ends   stopped at {pc:#010x} in {} after {steps} steps: {stop:?}\n",
                name(*pc)
            ));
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
                out.push_str(&format!("  reads  {address:#010x}: {what}\n"));
            }
            Ending::Stopped
        }
        run::Ended::Unmade => {
            out.push_str("  ends   not run: the sentinel lies in a segment\n");
            Ending::Unmade
        }
    }
}
