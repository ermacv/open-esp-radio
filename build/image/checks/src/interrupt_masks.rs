//! Who masks interrupts: every instruction of the runtime image that clears
//! `mstatus.MIE` or writes the CLIC's threshold, with the function that holds
//! it. A report, never a gate: no list of allowed functions, no count.
//!
//! The image is decoded once ([`sites`]): the masking instructions, and the
//! ones that set `mstatus.MIE` again, which the report does not list but the
//! longest stretches under a mask end at (`crate::stretches`).
//!
//! The CSR numbers are the architecture's, from `oer-portable-machine-riscv` (its
//! `SOURCE:` lines): `mstatus` and the CLIC's `mintthresh`.

use oer_analysis_riscv_decode::Extensions;
pub(crate) use oer_build_image_report::masks::Mask;
use oer_build_image_report::masks::{MaskSite, Masking, Masks};
use oer_portable_values_address_space::{Address, Image as Space, Offset};

use oer_analysis_riscv_decode::{Csr, CsrOp, Instruction, Operand, Reg};

use crate::{Result, stack::Image};

/// `mstatus.MIE`, bit 3.
///
/// SOURCE: RISC-V Privileged Architecture, "Machine Status Register
/// (mstatus)", `MIE` (bit 3).
const MIE: u32 = 1 << 3;

/// Whether `instruction` sets `mstatus.MIE`, or `mstatus` bits a register
/// names.
fn unmasks(instruction: &Instruction) -> bool {
    instruction.csr().is_some_and(
        |Csr {
             op, source, csr, ..
         }| {
            csr == oer_portable_machine_riscv::machine::MSTATUS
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
        (oer_portable_machine_riscv::machine::MSTATUS, CsrOp::Clear, Operand::Immediate(bits))
            if bits & MIE != 0 =>
        {
            Some(Mask::ClearsMie)
        }
        (
            oer_portable_machine_riscv::machine::MSTATUS,
            CsrOp::Clear,
            Operand::Register(register),
        ) if register != Reg::ZERO => Some(Mask::ClearsMstatusBits),
        (oer_portable_machine_riscv::machine::MSTATUS, CsrOp::Write, _) => {
            Some(Mask::WritesMstatus)
        }
        (oer_portable_machine_riscv::clic::MINTTHRESH, _, _) if writes => {
            Some(Mask::WritesThreshold)
        }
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
    pub(crate) address: Address<Space>,
    pub(crate) function: Address<Space>,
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
pub(crate) fn scan(address: Address<Space>, code: &[u8], set: Extensions) -> Vec<Site> {
    let mut sites = Vec::new();
    let mut at = 0_usize;
    let mut here = address;
    while let Some(bytes @ &[_, ..]) = code.get(at..) {
        let decoded = oer_analysis_riscv_decode::decode(bytes, set);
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
            .map(oer_analysis_riscv_decode::Decoded::instruction);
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
        let Some(next) = here.checked_add(Offset::from(length)) else {
            break;
        };
        here = next;
    }
    sites
}

/// Every site of the runtime image, by address, with the name of the
/// function that holds it: the one decoding the report and the masked
/// stretches read.
pub(crate) fn sites(image: &Image) -> Result<Vec<(Site, String)>> {
    let elf = oer_analysis_elf::Executable::read(&image.elf)?;
    let set = oer_build_image_stack::set::of_file(elf.contents())?;
    let mut rows = Vec::new();
    for function in &image.functions {
        let section = elf.section(function.section)?;
        let start = u64::from(function.address.get())
            .checked_sub(section.address)
            .ok_or("a function before its section")?;
        let start = usize::try_from(start)?;
        let end = start.saturating_add(usize::try_from(function.size.get())?);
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

/// The record's part of `rows`: each masking site, an unmask aside.
pub(crate) fn part(rows: &[(Site, String)]) -> Masks {
    Masks {
        sites: rows
            .iter()
            .filter_map(|(site, function)| {
                let found = match &site.found {
                    Found::Mask { instruction, mask } => Masking::Mask {
                        instruction: instruction.clone(),
                        does: *mask,
                    },
                    Found::Unmask => return None,
                    Found::Unread => Masking::Unread,
                };
                Some(MaskSite {
                    address: site.address.get(),
                    found,
                    function: function.clone(),
                })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests;
