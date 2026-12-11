//! RV32 instruction lifting. Compressed forms are expanded by the pinned decoder.
use super::*;
use oer_tools_analysis_riscv_decode::{
    Access, AccessKind, AmoOp, Comparison, Computation, Direction, Extend, FenceSet, Input,
    IntegerOp, LoadWidth, Memory, Reg, Register, Width, list_registers,
};
impl FunctionSemantics for RiscvDecoder {
    fn branch(&self, bytes: &[u8]) -> Option<(Comparison, Operand, Operand)> {
        let Flow::Branch {
            comparison,
            left,
            right,
            ..
        } = self.instruction(bytes)?.0.flow()
        else {
            return None;
        };
        Some((
            comparison,
            Operand::Register(left.number()),
            Operand::Register(right.number()),
        ))
    }

    /// `wfi` alone: the hart may wait for an interrupt, whose handler may
    /// change memory; it changes no register.
    fn interrupt_wait(&self, bytes: &[u8]) -> bool {
        matches!(self.instruction(bytes), Some((Instruction::Wfi, _)))
    }

    fn unfollowed_reads(&self, bytes: &[u8]) -> u32 {
        match self.instruction(bytes) {
            // A CSR access's source, and an F operation's integer operands
            // (an F load's or store's base is an address, which the model
            // reads): the integer registers the model does not follow.
            // `x0` is never among them.
            Some((instruction, _))
                if instruction.csr().is_some()
                    || (instruction.extension() == Some(Extension::F)
                        && instruction.memory() == Memory::None) =>
            {
                instruction.reads().integers().fold(0, |mask, register| {
                    mask | 1u32.wrapping_shl(u32::from(register.number()))
                })
            }
            _ if self.lift(bytes).operation() == SemanticOp::Unsupported => !1,
            _ => 0,
        }
    }

    fn lift(&self, bytes: &[u8]) -> Lifted {
        let Some((instruction, _)) = self.instruction(bytes) else {
            return Lifted::one(SemanticOp::Unsupported);
        };
        let flow = instruction.flow();
        let link = match flow {
            // An environment call and a breakpoint leave for a handler the
            // model does not follow.
            Flow::Trap(Trap::EnvironmentCall | Trap::Breakpoint) => {
                return Lifted::one(SemanticOp::Unsupported);
            }
            Flow::Jump { link, .. } => Some(SemanticOp::Link {
                dest: link.written().map_or(0, |register| register.number()),
            }),
            // A return is `jalr x0`: it links no register.
            Flow::Return { .. } => Some(SemanticOp::Link { dest: 0 }),
            Flow::Next | Flow::Branch { .. } | Flow::TrapReturn(_) | Flow::Trap(Trap::Illegal) => {
                None
            }
        };
        // A CSR access's only integer-register effect is the old CSR value,
        // outside the integer model.
        if let Some(csr) = instruction.csr() {
            return Lifted::one(SemanticOp::Opaque {
                dest: csr.dest.number(),
            });
        }
        if let Some(fence) = instruction.fence() {
            let bits = |s: FenceSet| {
                u8::from(s.device_input) * 8
                    + u8::from(s.device_output) * 4
                    + u8::from(s.memory_read) * 2
                    + u8::from(s.memory_write)
            };
            return Lifted::one(SemanticOp::Fence {
                fm: fence.fm,
                predecessor: bits(fence.pred),
                successor: bits(fence.succ),
            });
        }
        // The specification's order: a Zcmp form's accesses, then its
        // computations, then its return.
        let lifted = Lifted::steps_of(
            accesses(instruction.memory())
                .chain(instruction.value().computations().map(computation))
                .chain(link),
        );
        if !lifted.steps().is_empty() {
            return lifted;
        }
        // An F operation's only integer effect is its integer destination.
        Lifted::one(match instruction.writes().integers().next() {
            Some(dest) => SemanticOp::Opaque {
                dest: dest.number(),
            },
            None => SemanticOp::None,
        })
    }

    fn value_relocation(&self, r: &FunctionRelocation, operation: SemanticOp) -> ValueRelocation {
        let store = matches!(
            operation,
            SemanticOp::Memory {
                kind: MemoryKind::Store | MemoryKind::FloatStore,
                ..
            }
        );
        let kind = rv32::kind(r.relocation_type);
        let low = matches!(kind.role, Role::AbsoluteLow | Role::PcRelativeLow);
        if low && kind.field == rv32::Field::Store && !store
            || low
                && kind.field == rv32::Field::Immediate
                && !matches!(
                    operation,
                    SemanticOp::Integer {
                        op: IntegerOp::Add,
                        right: Operand::Immediate(_),
                        ..
                    } | SemanticOp::Memory {
                        kind: MemoryKind::Load | MemoryKind::FloatLoad,
                        ..
                    }
                )
        {
            return ValueRelocation::Unsupported;
        }
        match kind.role {
            Role::Hint | Role::Branch | Role::Jump => ValueRelocation::Ignore,
            Role::Call => ValueRelocation::CallUpper,
            Role::AbsoluteHigh => ValueRelocation::UpperAbsolute,
            Role::PcRelativeHigh => ValueRelocation::UpperPcRelative,
            Role::AbsoluteLow => ValueRelocation::LowerAbsolute,
            Role::PcRelativeLow => ValueRelocation::LowerPcRelative,
            Role::Word | Role::Other => ValueRelocation::Unsupported,
        }
    }
}

/// The registers of the longest Zcmp list, `{ra, s0-s11}`.
const LONGEST_LIST: usize = 13;

// A returning pop of the longest list is its loads, the zeroed `a0`, the
// raised `sp` and the return: every form fits a `Lifted`.
const _: () = {
    if LONGEST_LIST + 3 > MAX_STEPS {
        panic!("a Zcmp form has more steps than a lifted instruction holds")
    }
};

/// A computation as the model's operation: an operation of registers and
/// immediates, or an upper value (`lui`'s constant, `auipc`'s address).
fn computation(computation: Computation) -> SemanticOp {
    let operand = |input| match input {
        Input::Register(register) => Some(Operand::Register(register.number())),
        Input::Immediate(value) => Some(Operand::Immediate(value)),
        Input::Pc => None,
    };
    let Computation {
        op,
        dest,
        left,
        right,
    } = computation;
    let dest = dest.number();
    match (left, right) {
        (Input::Pc, Input::Immediate(value)) => SemanticOp::Upper {
            dest,
            value,
            pc_relative: true,
        },
        (Input::Immediate(a), Input::Immediate(b)) => SemanticOp::Upper {
            dest,
            value: op.evaluate(a, b),
            pc_relative: false,
        },
        _ => match (operand(left), operand(right)) {
            (Some(left), Some(right)) => SemanticOp::Integer {
                op,
                dest,
                left,
                right,
            },
            // The model's operand holds no PC but in an upper value.
            _ => SemanticOp::Unsupported,
        },
    }
}

/// An instruction's accesses as the model's operations: one access, or a
/// Zcmp form's words.
///
/// SOURCE: the RISC-V Code Size Reduction (Zc) specification v1.0, Zcmp,
/// the pseudo-code of each instruction: `cm.push` stores each listed
/// register from `sp - 4` down; `cm.pop` loads each from
/// `sp + stack_adj - 4` down, in the same order of registers (27 down to 8,
/// then 1, which [`list_registers`] gives).
fn accesses(memory: Memory) -> impl Iterator<Item = SemanticOp> {
    let (one, stack) = match memory {
        Memory::None => (None, None),
        Memory::Access(access) => (Some(access_of(access)), None),
        Memory::Stack(stack) => (None, Some(stack)),
    };
    let words = stack.into_iter().flat_map(|stack| {
        let (kind, top) = match stack.direction {
            Direction::Push => (MemoryKind::Store, 0_u32),
            Direction::Pop => (MemoryKind::Load, stack.adjustment),
        };
        // At most 13 words below a top of at most 112 bytes.
        list_registers(stack.list)
            .zip((1..).map(move |k: u32| top.wrapping_sub(k.wrapping_mul(4)).cast_signed()))
            .map(move |(register, displacement)| SemanticOp::Memory {
                kind,
                base: Reg::SP.number(),
                displacement,
                width: 4,
                dest: (kind == MemoryKind::Load).then_some(register.number()),
                source: (kind == MemoryKind::Store).then_some(register.number()),
                swap: false,
                signed: false,
            })
    });
    one.into_iter().chain(words)
}

/// One access as the model's memory operation. A float register is
/// outside the integer model: a float access names no register.
fn access_of(access: Access) -> SemanticOp {
    let integer = |register| match register {
        Register::Integer(register) => Some(register.number()),
        Register::Float(_) => None,
    };
    let bytes = |width| match width {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    };
    let (kind, width, dest, source, swap, signed) = match access.kind {
        AccessKind::Load { into, width } => (
            match into {
                Register::Integer(_) => MemoryKind::Load,
                Register::Float(_) => MemoryKind::FloatLoad,
            },
            bytes(width.width()),
            integer(into),
            None,
            false,
            matches!(
                width,
                LoadWidth::Byte(Extend::Sign) | LoadWidth::Half(Extend::Sign)
            ),
        ),
        AccessKind::Store { from, width } => (
            match from {
                Register::Integer(_) => MemoryKind::Store,
                Register::Float(_) => MemoryKind::FloatStore,
            },
            bytes(width),
            None,
            integer(from),
            false,
            false,
        ),
        AccessKind::LoadReserved { into } => (
            MemoryKind::LoadReserved,
            4,
            Some(into.number()),
            None,
            false,
            false,
        ),
        AccessKind::StoreConditional { from, result } => (
            MemoryKind::StoreConditional,
            4,
            Some(result.number()),
            Some(from.number()),
            false,
            false,
        ),
        AccessKind::Atomic { op, from, into } => (
            MemoryKind::Atomic,
            4,
            Some(into.number()),
            Some(from.number()),
            op == AmoOp::Swap,
            false,
        ),
    };
    SemanticOp::Memory {
        kind,
        base: access.base.number(),
        displacement: access.displacement,
        width,
        dest,
        source,
        swap,
        signed,
    }
}

#[cfg(test)]
mod tests;
