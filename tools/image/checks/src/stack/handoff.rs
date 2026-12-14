//! The end of the bootstrap's stack path: its jump into stage two.
//!
//! The bootstrap enters stage two at an address it knows at build time and
//! never uses its own stack again. The stack policy names the entry's symbol
//! in the stage-two ELF (`handoff`); the path ends at the entry only after
//! both facts are verified, each in the ELF that holds it:
//!
//! 1. in the bootstrap, an indirect jump whose register provably holds the
//!    entry's address;
//! 2. in stage two, every path from the entry installs the stack pointer
//!    (`sp` = the boot hart task stack's top) before anything reads `sp` or
//!    leaves the function other than through a call that does the same.
//!
//! Anything else stays a hole, as before.

use oer_tools_analysis_riscv_decode::Extensions;
use oer_tools_analysis_riscv_decode::{Address, Image as Space, Offset};
use std::collections::BTreeSet;

use oer_tools_analysis_elf::Executable;
use oer_tools_analysis_riscv_decode::{
    Computation, Flow, Imm, Input, Instruction, IntegerOp, Link, Reg, Register, Target, decode,
};
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::{FunctionSemantics, SemanticOp};
use oer_tools_image_stack::Fact;

use super::{Image, Result};

/// The verified end of a bootstrap stack path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Handoff {
    pub symbol: String,
    pub entry: Address<Space>,
    /// The bootstrap's jump sites to the entry, with their functions.
    pub sites: Vec<(Address<Space>, String)>,
}

impl Handoff {
    pub fn render(&self) -> String {
        let mut out = format!(
            "path end: stage-two entry `{}` ({:#010x}); it installs its stack pointer before any \
             stack access\n",
            self.symbol, self.entry
        );
        for (site, function) in &self.sites {
            out.push_str(&format!("  jump at {site:#010x} in {function}\n"));
        }
        out
    }
}

impl Image {
    /// End the stack path of every jump out of this (bootstrap) image whose
    /// register holds the address of `symbol` in the stage-two ELF bytes
    /// `stage_two`, after verifying that the entry installs `stack_top` as
    /// its stack pointer first.
    pub fn end_path_at_stage_two(
        &mut self,
        symbol: &str,
        stage_two: &[u8],
        stack_top: &str,
    ) -> Result<Handoff> {
        let elf = oer_tools_analysis_riscv_program::rv32::executable(stage_two)?;
        let set = oer_tools_image_stack::set::of_file(elf.contents())?;
        let entry = Address::of_field(
            "handoff address",
            elf.address(symbol).ok_or_else(|| {
                format!("the stage-two ELF has no `{symbol}`, the bootstrap policy's handoff")
            })?,
        )?;
        let top = u32::try_from(
            elf.address(stack_top)
                .ok_or_else(|| format!("the stage-two ELF has no `{stack_top}`"))?,
        )?;
        installs_stack_pointer(&elf, set, entry, top, 0, &mut BTreeSet::new())
            .map_err(|problem| format!("stage-two entry `{symbol}`: {problem}"))?;

        let own = oer_tools_analysis_riscv_program::rv32::executable(&self.elf)?;
        let own_set = oer_tools_image_stack::set::of_file(own.contents())?;
        let mut sites = Vec::new();
        for facts in self.analysis.functions.values() {
            for transfer in &facts.transfers {
                // The analysis may have found the constant itself; otherwise
                // the jump is a hole and the constant is read from the code.
                let goes_there = match transfer.target {
                    Some(target) => target == entry,
                    None => {
                        constant_jump_target(&own, own_set, &facts.function, transfer.site)
                            == Some(entry)
                    }
                };
                if transfer.kind == oer_tools_image_stack::TransferKind::Tail && goes_there {
                    sites.push((transfer.site, self.function_at(transfer.site)));
                }
            }
        }
        if sites.is_empty() {
            return Err(format!(
                "the bootstrap policy names handoff `{symbol}` ({entry:#010x}), but no jump of the \
                 bootstrap provably goes there"
            )
            .into());
        }
        for (site, _) in &sites {
            self.resolutions.add(*site, Fact::StageTwoEntry, [entry]);
        }
        self.resolutions.add_exit(entry);
        Ok(Handoff {
            symbol: symbol.to_owned(),
            entry,
            sites,
        })
    }
}

/// The file bytes of `function`: found by its address, in the section that
/// holds all of them.
pub(super) fn function_code<'a>(
    elf: &Executable<'a>,
    function: &oer_tools_analysis_riscv_program::code::Function,
) -> Option<&'a [u8]> {
    let address = u64::from(function.address.get());
    let section = elf.sections().find(|section| section.contains(address))?;
    let start = usize::try_from(address.checked_sub(section.address)?).ok()?;
    section
        .data
        .get(start..start.checked_add(function.size as usize)?)
}

/// A `lui`'s destination and constant: a computation of no register and
/// no PC.
fn constant(instruction: Instruction) -> Option<(Reg, u32)> {
    match instruction.value().single()? {
        computation @ Computation {
            left: Input::Immediate(_),
            right: Input::Immediate(_),
            ..
        } => Some((computation.dest, computation.constant(Address::new(0))?)),
        _ => None,
    }
}

/// An `addi dest, src1, imm` (and its compressed forms): its destination,
/// source and immediate.
fn add_immediate(instruction: Instruction) -> Option<(Reg, Reg, u32)> {
    match instruction.value().single()? {
        Computation {
            op: IntegerOp::Add,
            dest,
            left: Input::Register(src1),
            right: Input::Immediate(imm),
        } => Some((dest, src1, imm)),
        _ => None,
    }
}

/// The address a `jr` at `site` in `function` jumps to, when it is the
/// `lui`/`addi` constant (`li`) written to its register by the two
/// instructions right before it, and no branch or jump of the function lands
/// on either the `addi` or the `jr` (the constant is the only way in).
pub(super) fn constant_jump_target(
    elf: &Executable<'_>,
    set: Extensions,
    function: &oer_tools_analysis_riscv_program::code::Function,
    site: Address<Space>,
) -> Option<Address<Space>> {
    let code = function_code(elf, function)?;
    let mut instructions = Vec::new();
    let mut offset = 0;
    while offset < code.len() {
        // An encoding outside the decoder's set still has its length in its
        // low bits and cannot be a branch the scan misses. Past one longer
        // than 32 bits nothing is read: a site there is not a constant's.
        let (instruction, length) = match decode(&code[offset..], set) {
            Ok(decoded) => (Some(decoded.instruction()), decoded.length().bytes()),
            Err(refusal) => (None, refusal.length()?.bytes()),
        };
        instructions.push((
            function
                .address
                .checked_add(Offset::of_field("code offset", u64::try_from(offset).ok()?).ok()?)?,
            instruction,
            length as u32,
        ));
        offset += length;
    }
    let at = instructions.iter().position(|&(pc, ..)| pc == site)?;
    let [(lui_pc, lui, _), (addi_pc, addi, _), (_, jump, _)] =
        instructions.get(at.checked_sub(2)?..=at)?
    else {
        return None;
    };
    let Some((base, offset, Link::Nothing)) = jump.and_then(through) else {
        return None;
    };
    let (Some((upper, uimm)), Some((low, src1, imm))) =
        (lui.and_then(constant), addi.and_then(add_immediate))
    else {
        return None;
    };
    if upper != base || low != base || src1 != base {
        return None;
    }
    // An `li`-then-`jr` pair jumps to a constant; a return jumps out.
    let constant_jump = |index: usize| {
        let Some(previous) = index
            .checked_sub(2)
            .and_then(|first| instructions.get(first..index))
        else {
            return false;
        };
        matches!(
            (
                previous[0].1.and_then(constant),
                previous[1].1.and_then(add_immediate),
                instructions[index].1.and_then(through),
            ),
            (Some((a, _)), Some((b, c, _)), Some((base, ..))) if a == b && b == c && c == base
        )
    };
    let joined = instructions
        .iter()
        .enumerate()
        .any(|(index, &(pc, instruction, _))| {
            // An encoding outside the set transfers no control the scan
            // follows.
            match instruction.map(Instruction::flow) {
                Some(
                    Flow::Branch { offset, .. }
                    | Flow::Jump {
                        target: Target::Direct { offset },
                        ..
                    },
                ) => {
                    [*addi_pc, site].contains(&Address::new(pc.get().wrapping_add(offset.as_u32())))
                }
                // A computed jump inside the function could land anywhere.
                Some(Flow::Jump {
                    target: Target::Indirect { base, .. },
                    link: Link::Nothing,
                }) => !matches!(base, Reg::RA | Reg::T0) && !constant_jump(index),
                _ => false,
            }
        });
    let _ = lui_pc;
    // The register's value becomes an address where the jump uses it as one.
    (!joined).then(|| Address::new(uimm.wrapping_add(imm).wrapping_add(offset.as_u32()) & !1))
}

/// The register a jump through a register (a return among them) reads its
/// target from, its offset and its link. A `jalr` reads its base before it
/// writes its link; a returning `cm.popret` loads `ra` first, so no earlier
/// constant is its target: none for it.
fn through(instruction: Instruction) -> Option<(Reg, Imm, Link)> {
    match instruction.flow() {
        Flow::Jump {
            target: Target::Indirect { base, offset },
            link,
        } => Some((base, offset, link)),
        Flow::Return { through } if !instruction.writes().contains(Register::Integer(through)) => {
            Some((through, Imm::ZERO, Link::Nothing))
        }
        _ => None,
    }
}

/// How deep calls before the installation may nest.
const CALL_DEPTH: usize = 4;
/// Most instructions the scan visits in one entry.
const STEP_LIMIT: usize = 4096;

/// Whether every path from `entry` installs `sp = top` before reading `sp`,
/// leaving the function, or reaching an instruction the scan does not know.
/// A call is followed into its callee, which must do the same; the
/// installation then holds on return.
pub(super) fn installs_stack_pointer(
    elf: &Executable<'_>,
    set: Extensions,
    entry: Address<Space>,
    top: u32,
    depth: usize,
    calls: &mut BTreeSet<Address<Space>>,
) -> std::result::Result<(), String> {
    if depth > CALL_DEPTH {
        return Err("calls nest too deeply before the stack pointer is installed".into());
    }
    let function = oer_tools_analysis_riscv_program::code::functions(elf)
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|function| function.address == entry)
        .ok_or_else(|| format!("{entry:#010x} is not the start of a function"))?;
    let code = function_code(elf, &function).ok_or("the function's bytes are not in the file")?;
    let end = Offset::of_field("function size", u64::from(function.size))
        .ok()
        .and_then(|size| entry.checked_add(size))
        .ok_or_else(|| format!("{entry:#010x} ends past the address space"))?;
    let mut seen = BTreeSet::new();
    let mut pending = vec![(entry, None::<(Reg, u32)>)];
    while let Some((pc, upper)) = pending.pop() {
        if !seen.insert((pc, upper)) {
            continue;
        }
        if seen.len() > STEP_LIMIT {
            return Err("the scan exceeds its step limit".into());
        }
        let Some((offset, bytes)) = pc
            .checked_sub(entry)
            .and_then(|offset| usize::try_from(offset.get()).ok())
            .and_then(|offset| code.get(offset..).map(|bytes| (offset, bytes)))
        else {
            return Err(format!("control leaves the function at {pc:#010x}"));
        };
        let decoded =
            decode(bytes, set).map_err(|_| format!("undecodable instruction at {pc:#010x}"))?;
        let (instruction, length) = (decoded.instruction(), decoded.length().bytes());
        let next = pc
            .checked_add(Offset::from(decoded.length()))
            .ok_or_else(|| format!("control leaves the address space at {pc:#010x}"))?;
        // A target is the value the machine computes from the PC.
        let relative = |displacement: u32| Address::new(pc.get().wrapping_add(displacement));
        let within = |target: Address<Space>| target >= entry && target < end;
        match instruction.flow() {
            Flow::Jump {
                target: Target::Direct { offset },
                link,
            } => {
                let target = relative(offset.as_u32());
                if link == Link::Nothing {
                    if !within(target) {
                        return Err(format!("the jump at {pc:#010x} leaves the function"));
                    }
                    pending.push((target, None));
                } else {
                    // A call: the callee installs the stack pointer, so the path ends.
                    call(elf, set, target, top, depth, calls, pc)?;
                }
                continue;
            }
            Flow::Jump {
                target: Target::Indirect { base, offset },
                link,
            } => match (upper, link) {
                (Some((register, value)), Link::Call(Reg::RA)) if register == base => {
                    let target = Address::new(value.wrapping_add(offset.as_u32()) & !1);
                    call(elf, set, target, top, depth, calls, pc)?;
                    continue;
                }
                _ => {
                    return Err(format!(
                        "the indirect jump at {pc:#010x} is not a call to a known function"
                    ));
                }
            },
            Flow::Return { .. } => {
                return Err(format!(
                    "the indirect jump at {pc:#010x} is not a call to a known function"
                ));
            }
            Flow::Branch {
                offset,
                left: src1,
                right: src2,
                ..
            } => {
                if src1 == Reg::SP || src2 == Reg::SP {
                    return Err(format!("the branch at {pc:#010x} reads sp"));
                }
                let target = relative(offset.as_u32());
                if !within(target) {
                    return Err(format!("the branch at {pc:#010x} leaves the function"));
                }
                pending.push((target, None));
                pending.push((next, None));
                continue;
            }
            Flow::Next | Flow::TrapReturn(_) | Flow::Trap(_) => {}
        }
        // The installation: `auipc sp, hi` followed by `addi sp, sp, lo`
        // forms `top`; nothing else may write or read `sp`.
        if let Some(Computation {
            op: IntegerOp::Add,
            dest: Reg::SP,
            left: Input::Pc,
            right: Input::Immediate(uimm),
        }) = instruction.value().single()
        {
            let value = pc.get().wrapping_add(uimm);
            let Some((dest, src1, imm)) = code
                .get(offset + length..)
                .and_then(|rest| decode(rest, set).ok())
                .and_then(|decoded| add_immediate(decoded.instruction()))
            else {
                return Err(format!(
                    "the write of sp at {pc:#010x} is not `la sp, symbol`"
                ));
            };
            if dest != Reg::SP || src1 != Reg::SP || value.wrapping_add(imm) != top {
                return Err(format!(
                    "sp is not set to the boot hart task stack's top at {pc:#010x}"
                ));
            }
            continue;
        }
        let operation = RiscvDecoder::new(set).lift(bytes).operation();
        let upper_now = instruction
            .value()
            .single()
            .and_then(|computation| Some((computation.dest, computation.constant(pc)?)));
        let sp = Register::Integer(Reg::SP);
        // A CSR access (`csrr t0, mhartid`) touches no memory: it may
        // neither write `sp` nor read it before the installation.
        if instruction.csr().is_some() {
            if instruction.writes().contains(sp) {
                return Err(format!("sp is written at {pc:#010x} by a CSR access"));
            }
            if instruction.reads().contains(sp) {
                return Err(format!(
                    "sp is read at {pc:#010x} by a CSR access before it is installed"
                ));
            }
            pending.push((next, None));
            continue;
        }
        match operation {
            SemanticOp::Integer { dest: 2, .. } | SemanticOp::Upper { dest: 2, .. } => {
                return Err(format!(
                    "sp is written at {pc:#010x} other than by `la sp, symbol`"
                ));
            }
            SemanticOp::Integer { .. } | SemanticOp::Upper { .. } | SemanticOp::Fence { .. } => {}
            SemanticOp::Memory { dest: Some(2), .. } => {
                return Err(format!("sp is loaded at {pc:#010x}"));
            }
            SemanticOp::Memory { .. } => {}
            _ => {
                return Err(format!(
                    "the instruction at {pc:#010x} is not one the scan knows"
                ));
            }
        }
        if instruction.reads().contains(sp) {
            return Err(format!("sp is read at {pc:#010x} before it is installed"));
        }
        pending.push((
            next,
            upper_now.filter(|_| matches!(operation, SemanticOp::Upper { .. })),
        ));
    }
    Ok(())
}

fn call(
    elf: &Executable<'_>,
    set: Extensions,
    target: Address<Space>,
    top: u32,
    depth: usize,
    calls: &mut BTreeSet<Address<Space>>,
    site: Address<Space>,
) -> std::result::Result<(), String> {
    if !calls.insert(target) {
        return Err(format!(
            "the call at {site:#010x} repeats a callee on the path"
        ));
    }
    let result = installs_stack_pointer(elf, set, target, top, depth + 1, calls)
        .map_err(|problem| format!("callee {target:#010x} of the call at {site:#010x}: {problem}"));
    calls.remove(&target);
    result
}
