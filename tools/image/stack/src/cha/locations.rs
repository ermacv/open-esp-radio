//! PC-specific storage fields and register aliases, prepared once per audit.
use super::{Field, TypeFacts};
use crate::dwarf::locations::Place;
use crate::image::{Walk, length};
use oer_portable_address_space::{Address, Image, Offset};
use oer_tools_analysis_elf::dwarf::gimli;
use oer_tools_analysis_riscv_decode::IntegerOp;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Locations {
    /// Equal register values at a memory operand, proved by moves since
    /// the last CFG merge. Only nontrivial equivalences are retained.
    pub(super) aliases: BTreeMap<(Address<Image>, u8), u32>,
    /// Potential alternate entries, collected in the alias pass. Section
    /// identities prevent equal numerical PCs in different sections merging.
    pub(super) entries: BTreeSet<(oer_tools_analysis_elf::SectionIndex, Address<Image>)>,
    /// An unknown local jump or decoding gap prevents a straight-line proof.
    pub(super) unclosed:
        BTreeMap<(oer_tools_analysis_elf::SectionIndex, Address<Image>), Address<Image>>,
}

impl Locations {
    /// Function-pointer fields at a machine memory operand. Registers named
    /// by DWARF describe their values at this PC, so no ABI/register-layout
    /// guess or scope extension is needed.
    pub(super) fn fields(
        &self,
        types: &TypeFacts,
        pc: Address<Image>,
        base: Reg,
        displacement: i32,
        control: &mut Work,
    ) -> Result<BTreeSet<Field>> {
        let mut fields = BTreeSet::new();
        let Some(debug) = types.locations.as_ref() else {
            return Ok(fields);
        };
        let aliases = self
            .aliases
            .get(&(pc, base.number()))
            .copied()
            .unwrap_or(1 << base.number());
        for register in 0..32_u8 {
            if aliases & (1 << register) == 0 {
                continue;
            }
            for location in debug.registers.get(&register).into_iter().flatten() {
                control.checkpoint(1)?;
                if pc < location.start || pc >= location.end {
                    continue;
                }
                let Some(ty) = debug.variable_type(location.owner) else {
                    continue;
                };
                let Some((_, record)) = types.resolve(ty) else {
                    continue;
                };
                match location.place {
                    Place::Register(_) | Place::Pointer(_, _) => {
                        // A register piece of an aggregate is not a pointer to
                        // that aggregate. Only the complete pointer is a base.
                        if location.offset != Offset::new(0)
                            || location.bytes.is_some_and(|bytes| bytes != Offset::WORD)
                            || record.tag != gimli::DW_TAG_pointer_type
                        {
                            continue;
                        }
                        let shift = match location.place {
                            Place::Pointer(_, shift) => i64::from(shift.get()),
                            _ => 0,
                        };
                        if let (Some(target), Ok(offset)) = (
                            record.target,
                            u64::try_from(i64::from(displacement) - shift),
                        ) {
                            types.fields_at(target, offset, 0, &mut fields);
                        }
                    }
                    Place::Memory(_, shift) => {
                        let Ok(at) =
                            u64::try_from(i64::from(displacement) - i64::from(shift.get()))
                        else {
                            continue;
                        };
                        let Some(bytes) = location
                            .bytes
                            .map(|bytes| u64::from(bytes.get()))
                            .or_else(|| types.size(ty))
                        else {
                            continue;
                        };
                        if at.checked_add(4).is_some_and(|end| end <= bytes) {
                            types.fields_at(
                                ty,
                                u64::from(location.offset.get()) + at,
                                0,
                                &mut fields,
                            );
                        }
                    }
                    Place::Unknown => {}
                }
            }
        }
        Ok(fields)
    }

    pub(super) fn field(
        &self,
        types: &TypeFacts,
        pc: Address<Image>,
        base: Reg,
        displacement: i32,
        control: &mut Work,
    ) -> Result<Option<Field>> {
        let found = self.fields(types, pc, base, displacement, control)?;
        Ok(if found.len() == 1 {
            found.first().copied()
        } else {
            None
        })
    }

    pub(super) fn read_aliases(
        &mut self,
        image: &ImageFacts<'_>,
        control: &mut Work,
    ) -> Result<()> {
        let isa = crate::set::decoder(image)?;
        let identity = || std::array::from_fn::<_, 32, _>(|register| 1_u32 << register);
        for function in image.functions() {
            let code = crate::image::function_bytes(image.file(), function)?;
            let mut merges = BTreeSet::new();
            let mut walk = Walk::of(function);
            let mut unsupported_jump = None;
            while let Some(bytes) = code.get(walk.index..) {
                control.checkpoint(1)?;
                if bytes.is_empty() {
                    break;
                }
                let pc = walk.pc;
                let Some(decoded) = isa.decode(bytes) else {
                    unsupported_jump = Some(pc);
                    break;
                };
                match decoded.flow {
                    InstructionFlow::Branch { displacement }
                    | InstructionFlow::Jump { displacement, .. } => {
                        // The target is the machine's word, wrapping as RV32 does.
                        let target = Address::new(pc.get().wrapping_add(displacement as u32));
                        let owner = image.functions().partition_point(|f| f.address <= target);
                        let target_section = owner
                            .checked_sub(1)
                            .and_then(|index| image.functions().get(index))
                            .filter(|f| crate::inside(f, target))
                            .map_or(function.section, |f| f.section);
                        self.entries.insert((target_section, target));
                        merges.insert(target);
                    }
                    InstructionFlow::Indirect { link: false, .. } => unsupported_jump = Some(pc),
                    _ => {}
                }
                if !length(decoded.length).is_some_and(|length| walk.step(length)) {
                    break;
                }
            }
            // An unknown intra-function jump may give a later block an
            // unseen predecessor; no alias deduction is made in this case.
            if let Some(site) = unsupported_jump {
                self.unclosed
                    .insert((function.section, function.address), site);
                continue;
            }
            let mut aliases = identity();
            let mut walk = Walk::of(function);
            while let Some(bytes) = code.get(walk.index..) {
                control.checkpoint(1)?;
                let pc = walk.pc;
                let Some(decoded) = isa.decode(bytes) else {
                    break;
                };
                if merges.contains(&pc) {
                    aliases = identity();
                }
                let op = isa.lift(bytes).operation();
                // The key is the register's number, as the debug
                // information's register locations name it.
                if let SemanticOp::Memory { base, .. } = op
                    && let Some(group) = aliases.get(base.get()).copied()
                    && group.count_ones() > 1
                {
                    self.aliases.insert((pc, base.number()), group);
                }
                let copied = copy(op).and_then(|(dest, source)| {
                    aliases
                        .get(source.get())
                        .copied()
                        .map(|group| (dest, group))
                });
                if let Some(dest) = op.destination_register().filter(|dest| *dest != Reg::ZERO) {
                    for group in &mut aliases {
                        *group &= !(1 << dest.number());
                    }
                    if let Some(group) = aliases.get_mut(dest.get()) {
                        *group = 1 << dest.number();
                    }
                }
                if let Some((dest, source)) = copied {
                    let group = source | (1 << dest.number());
                    for (register, members) in aliases.iter_mut().enumerate() {
                        if group & (1 << register) != 0 {
                            *members = group;
                        }
                    }
                }
                if decoded.flow != InstructionFlow::Next || !isa.is_base(bytes) {
                    aliases = identity();
                }
                if !length(decoded.length).is_some_and(|length| walk.step(length)) {
                    break;
                }
            }
        }
        Ok(())
    }
}

/// A copy of one register into another, `(dest, source)`: `dest = source +
/// 0`, `dest = zero + source` or `dest = source + zero`, neither of them
/// `zero`.
fn copy(op: SemanticOp) -> Option<(Reg, Reg)> {
    let SemanticOp::Integer {
        op: IntegerOp::Add,
        dest,
        left,
        right,
    } = op
    else {
        return None;
    };
    let source = match (left, right) {
        (Operand::Register(source), Operand::Immediate(0)) => source,
        (Operand::Register(zero), Operand::Register(source))
        | (Operand::Register(source), Operand::Register(zero))
            if zero == Reg::ZERO =>
        {
            source
        }
        _ => return None,
    };
    (dest != Reg::ZERO && source != Reg::ZERO).then_some((dest, source))
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    fn add(dest: Reg, left: Operand, right: Operand) -> SemanticOp {
        SemanticOp::Integer {
            op: IntegerOp::Add,
            dest,
            left,
            right,
        }
    }

    #[test]
    fn a_copy_is_an_addition_of_zero_either_way() {
        use Operand::{Immediate as I, Register as R};
        let (t1, a0) = (Reg::constant::<6>(), Reg::A0);
        for op in [
            add(t1, R(a0), I(0)),
            add(t1, R(Reg::ZERO), R(a0)),
            add(t1, R(a0), R(Reg::ZERO)),
        ] {
            assert_eq!(copy(op), Some((t1, a0)), "{op:?}");
        }
        for op in [
            add(t1, R(a0), I(4)),
            add(t1, R(a0), R(Reg::SP)),
            add(Reg::ZERO, R(a0), I(0)),
            add(t1, R(Reg::ZERO), I(0)),
            add(t1, R(Reg::ZERO), R(Reg::ZERO)),
        ] {
            assert_eq!(copy(op), None, "{op:?}");
        }
    }
}
