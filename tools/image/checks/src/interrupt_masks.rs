//! Who masks interrupts: every instruction of the runtime image that clears
//! `mstatus.MIE` or writes the CLIC's threshold, with the function that holds
//! it. A report, never a gate: no list of allowed functions, no count.
//!
//! The image is decoded once ([`sites`]): the masking instructions, and the
//! ones that set `mstatus.MIE` again, which the report does not list but the
//! longest stretches under a mask end at (`crate::stretches`).
//!
//! The CSR numbers are the architecture's, from `oer-portable-riscv` (its
//! `SOURCE:` lines): `mstatus` and the CLIC's `mintthresh`.

use oer_tools_analysis_riscv_decode::Extensions;
use std::fmt::Write as _;

use oer_tools_analysis_riscv_decode::{Csr, CsrOp, Instruction, Operand, Reg};

use crate::{Result, stack::Image};

pub const REPORT: &str = "interrupt-masks.txt";

/// `mstatus.MIE`, bit 3.
///
/// SOURCE: RISC-V Privileged Architecture, "Machine Status Register
/// (mstatus)", `MIE` (bit 3).
const MIE: u32 = 1 << 3;

/// What one instruction does to the hart's interrupts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mask {
    /// Clears `mstatus.MIE` by an immediate with bit 3.
    ClearsMie,
    /// Clears bits of `mstatus` named by a register: `MIE` among them or not.
    ClearsMstatusBits,
    /// Writes `mstatus` whole.
    WritesMstatus,
    /// Writes, sets or clears the CLIC's threshold.
    WritesThreshold,
}

impl Mask {
    const fn name(self) -> &'static str {
        match self {
            Self::ClearsMie => "clears mstatus.MIE",
            Self::ClearsMstatusBits => "clears mstatus bits by a register",
            Self::WritesMstatus => "writes mstatus",
            Self::WritesThreshold => "writes the threshold",
        }
    }
}

/// Whether `instruction` sets `mstatus.MIE`, or `mstatus` bits a register
/// names.
fn unmasks(instruction: &Instruction) -> bool {
    instruction.csr().is_some_and(
        |Csr {
             op, source, csr, ..
         }| {
            csr == oer_portable_riscv::machine::MSTATUS
                && op == CsrOp::Set
                && match source {
                    Operand::Immediate(bits) => bits & MIE != 0,
                    Operand::Register(register) => register != Reg::ZERO,
                }
        },
    )
}

/// What `instruction` does to the interrupts, if anything.
pub(crate) fn mask_of(instruction: &Instruction) -> Option<Mask> {
    let access @ Csr {
        op, source, csr, ..
    } = instruction.csr()?;
    let writes = access.writes_csr();
    match (csr, op, source) {
        (oer_portable_riscv::machine::MSTATUS, CsrOp::Clear, Operand::Immediate(bits))
            if bits & MIE != 0 =>
        {
            Some(Mask::ClearsMie)
        }
        (oer_portable_riscv::machine::MSTATUS, CsrOp::Clear, Operand::Register(register))
            if register != Reg::ZERO =>
        {
            Some(Mask::ClearsMstatusBits)
        }
        (oer_portable_riscv::machine::MSTATUS, CsrOp::Write, _) => Some(Mask::WritesMstatus),
        (oer_portable_riscv::clic::MINTTHRESH, _, _) if writes => Some(Mask::WritesThreshold),
        _ => None,
    }
}

/// What the scan found at one address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Found {
    /// A masking instruction: its text, its kind.
    Mask { instruction: String, mask: Mask },
    /// An instruction that sets `mstatus` bits, `MIE` among them or by a
    /// register: where a masked stretch may end.
    Unmask,
    /// An instruction longer than 32 bits: where the next one begins is
    /// unknown, so the rest of the function is not read.
    Unread,
}

/// One row of the scan: its address, its function's and what is there.
pub(crate) struct Site {
    pub(crate) address: u32,
    pub(crate) function: u32,
    pub(crate) found: Found,
}

impl Site {
    /// The mask written here; `None` for an unread rest.
    #[cfg(test)]
    pub(crate) fn mask(&self) -> Option<Mask> {
        match self.found {
            Found::Mask { mask, .. } => Some(mask),
            Found::Unmask | Found::Unread => None,
        }
    }
}

/// Every masking instruction of the function whose code is `code`, at
/// `address`, decoded from its start, each instruction stepped over by
/// the length its low bits give. A 16- or 32-bit instruction the decoder
/// refuses is stepped over and not reported: the decoder reads every
/// Zicsr encoding, so it accesses no CSR. One longer than 32 bits ends
/// the scan with a row of its own, so that the report says what it did not
/// read.
pub(crate) fn scan(address: u32, code: &[u8], set: Extensions) -> Vec<Site> {
    let mut sites = Vec::new();
    let mut at = 0_usize;
    while let Some(bytes @ &[_, ..]) = code.get(at..) {
        let here = address.saturating_add(u32::try_from(at).unwrap_or(u32::MAX));
        let decoded = oer_tools_analysis_riscv_decode::decode(bytes, set);
        let Some(length) =
            decoded.map_or_else(|refusal| refusal.length(), |decoded| Some(decoded.length()))
        else {
            sites.push(Site {
                address: here,
                function: address,
                found: Found::Unread,
            });
            break;
        };
        let instruction = decoded
            .ok()
            .map(oer_tools_analysis_riscv_decode::Decoded::instruction);
        let found = instruction.and_then(|instruction| match mask_of(&instruction) {
            Some(mask) => Some(Found::Mask {
                instruction: instruction.to_string(),
                mask,
            }),
            None => unmasks(&instruction).then_some(Found::Unmask),
        });
        if let Some(found) = found {
            sites.push(Site {
                address: here,
                function: address,
                found,
            });
        }
        at = at.saturating_add(length.bytes());
    }
    sites
}

/// Every site of the runtime image, by address, with the name of the
/// function that holds it: the one decoding the report and the masked
/// stretches read.
pub(crate) fn sites(image: &Image) -> Result<Vec<(Site, String)>> {
    let elf = oer_tools_analysis_elf::Executable::read(&image.elf)?;
    let set = oer_tools_image_stack::set::of_file(elf.contents())?;
    let mut rows = Vec::new();
    for function in &image.functions {
        let section = elf.section(function.section)?;
        let start = u64::from(function.address)
            .checked_sub(section.address)
            .ok_or("a function before its section")?;
        let start = usize::try_from(start)?;
        let end = start.saturating_add(usize::try_from(function.size)?);
        let Some(code) = section.data.get(start..end) else {
            continue;
        };
        let name = image
            .names
            .label(function.address)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{:#010x}", function.address));
        rows.extend(
            scan(function.address, code, set)
                .into_iter()
                .map(|site| (site, name.clone())),
        );
    }
    rows.sort_by_key(|(site, _)| site.address);
    Ok(rows)
}

pub(crate) fn render(rows: &[(Site, String)]) -> String {
    let mut report = String::from(
        "Instructions that clear mstatus.MIE or write the CLIC threshold (a report, not a check)\naddress\tinstruction\tdoes\tfunction\n",
    );
    let listed: Vec<&(Site, String)> = rows
        .iter()
        .filter(|(site, _)| site.found != Found::Unmask)
        .collect();
    if listed.is_empty() {
        report.push_str("none\n");
    }
    for (site, function) in listed {
        let (instruction, does) = match &site.found {
            Found::Mask { instruction, mask } => (instruction.as_str(), mask.name()),
            Found::Unmask => continue,
            Found::Unread => (
                "longer than 32 bits",
                "unknown: the rest of the function is not read",
            ),
        };
        // Writing into a String cannot fail.
        let _ = writeln!(
            report,
            "{:#010x}\t{instruction}\t{does}\t{function}",
            site.address
        );
    }
    report
}

#[cfg(test)]
mod tests;
