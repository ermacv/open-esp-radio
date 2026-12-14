//! Concrete RV32 execution of one function: a machine that fetches from
//! typed memory segments, decodes with `oer-tools-analysis-riscv-decode`
//! under the extensions its user gives it ([`Runs`]) and runs each
//! instruction as the unprivileged ISA defines it, over a [`Bus`] its user owns for every
//! address no segment holds and for the calls it takes.
//!
//! A run ends in one [`End`]: a return to the sentinel address, or a typed
//! [`Stop`] with its program counter. Nothing is guessed: a read nobody
//! owns, an instruction outside the set, a register the entry did not give
//! or a stack byte never written stops the run.
//!
//! The ISA: <https://docs.riscv.org/reference/isa/unpriv/>.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

mod base;
mod memory;
mod runs;
#[cfg(test)]
mod tests;

pub use base::Registers;
pub use memory::{Contents, Layout, Memory, Segment};
pub use oer_tools_analysis_riscv_decode::Reg;
pub use runs::{C, Implemented, M, Runs};

use memory::Fault;
use oer_portable_bounded::bits::U8;
use oer_tools_analysis_riscv_decode::{
    Access, AccessKind, Address, Computation, Extend, Extension, Flow, Image, Input, Instruction,
    Length, LoadWidth, LongerThan32Bits, Memory as Accesses, Register, Target, Trap as DecodedTrap,
    TrapReturn, decode, length,
};
use std::collections::BTreeMap;

/// The width of an access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Width {
    Byte,
    Half,
    Word,
}

impl Width {
    /// Its bytes.
    pub const fn bytes(self) -> u32 {
        match self {
            Self::Byte => 1,
            Self::Half => 2,
            Self::Word => 4,
        }
    }

    /// The width of the decoder's access.
    const fn of(width: oer_tools_analysis_riscv_decode::Width) -> Self {
        match width {
            oer_tools_analysis_riscv_decode::Width::Byte => Self::Byte,
            oer_tools_analysis_riscv_decode::Width::Half => Self::Half,
            oer_tools_analysis_riscv_decode::Width::Word => Self::Word,
        }
    }

    /// Its value's bits: the low `bytes` of a word.
    const fn mask(self) -> u32 {
        match self {
            Self::Byte => 0xff,
            Self::Half => 0xffff,
            Self::Word => u32::MAX,
        }
    }
}

/// What an access attempted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attempt {
    Fetch,
    Load,
    Store,
}

/// The bus's answer to a load.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Loaded {
    /// The value, its low `width` bytes taken.
    Value(u32),
    /// The bus owns no such address.
    NotMine,
    /// The bus owns the address but makes no access of this width.
    Refused,
}

/// The bus's answer to a store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stored {
    Done,
    /// The bus owns no such address.
    NotMine,
    /// The bus owns the address but makes no access of this width.
    Refused,
}

/// The bus's answer to a transfer of control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Called {
    /// The bus ran the callee itself, its results in the registers: the
    /// run goes on at `ra`, as after the callee's return.
    Taken,
    /// The code at the target runs.
    NotTaken,
}

/// Whether a load to the bus repeats one that changed nothing.
///
/// A load is `Unchanged` when its instruction is reached again with the
/// same address and the same registers as at its previous arrival, but for
/// its own destination, and with no store (to the bus or to a segment) and
/// no call (a jump that links) between the two. Only the device's answer
/// can end such a loop; a counted loop moves its counter, and its loads are
/// `Changed`. The first arrival at a load is `Changed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Repeat {
    Changed,
    Unchanged,
}

/// What the machine reaches outside its own memory: every address no
/// segment holds, and each transfer of control, which it may take.
pub trait Bus {
    /// A load of `width` at `address`, by the instruction at `pc`, and
    /// whether it repeats one that changed nothing.
    fn load(
        &mut self,
        address: Address<Image>,
        width: Width,
        pc: Address<Image>,
        repeat: Repeat,
    ) -> Loaded;
    /// A store of the low `width` bytes of `value` at `address`, by the
    /// instruction at `pc`.
    fn store(
        &mut self,
        address: Address<Image>,
        width: Width,
        value: u32,
        pc: Address<Image>,
    ) -> Stored;
    /// A jump or a call to `target`, its link already written: the bus
    /// takes it or leaves it to the code.
    fn call(&mut self, target: Address<Image>, registers: &mut Registers) -> Called;
}

/// Why a run stopped before its return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    /// Neither a segment nor the bus owns `address`.
    Unmapped {
        address: Address<Image>,
        attempt: Attempt,
    },
    /// An access not aligned to its width.
    Misaligned {
        address: Address<Image>,
        attempt: Attempt,
    },
    /// A store to code or to constants.
    ReadOnly { address: Address<Image> },
    /// A fetch from a segment that is not code.
    NotCode { address: Address<Image> },
    /// A parcel that is no instruction of the machine's [`Runs`]:
    /// reserved, illegal, of another extension or of RV64. The parcel's 16
    /// or 32 bits.
    Undecoded { parcel: u32 },
    /// An instruction whose meaning is a trap, which this machine has not.
    Trap(Trap),
    /// A return from a trap (`mret`, `sret`, `dret`): it ends a handler,
    /// and this machine models no privileged state to return to.
    TrapReturn(TrapReturn),
    /// `wfi`: a wait for an interrupt, which this machine has none of. It
    /// stops, rather than going on as if one came.
    Wfi,
    /// A read of a stack byte never written.
    UnwrittenStack { address: Address<Image> },
    /// A read of a register the entry did not give and no instruction set.
    UnsetRegister { register: u8 },
    /// The bus owns the address but refused the access's width.
    BusRefused {
        address: Address<Image>,
        width: Width,
    },
    /// The step budget ran out.
    Budget,
}

/// The instructions of the base whose meaning is a trap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trap {
    /// `ecall`: a call to the execution environment.
    Ecall,
    /// `ebreak`: a call to the debugger.
    Ebreak,
}

/// How a run ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum End {
    /// Control reached the sentinel: the registers as they stood then and
    /// the instructions run.
    Returned {
        registers: Box<Registers>,
        steps: u64,
    },
    /// The run stopped at `pc`, after `steps` instructions.
    Stopped {
        pc: Address<Image>,
        stop: Stop,
        steps: u64,
    },
}

/// A sentinel that a segment holds: a return there could not be told from
/// a jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SentinelHeld {
    pub sentinel: Address<Image>,
}

/// One machine: its memory, its registers and its program counter.
#[derive(Clone, Debug)]
pub struct Machine {
    memory: Memory,
    registers: Registers,
    pc: Address<Image>,
    sentinel: Address<Image>,
    /// The extensions it decodes and runs.
    runs: Runs,
    /// Each bus load's last arrival since the last store or call: its
    /// address and the registers but its destination.
    arrivals: BTreeMap<Address<Image>, (Address<Image>, Registers)>,
}

impl Machine {
    /// A machine about to run the function at `entry` with the extensions
    /// of `runs`, which returns to `sentinel` (`ra`); every other register
    /// but `x0` is unset until its user sets it.
    ///
    /// # Errors
    ///
    /// A segment holds `sentinel`.
    pub fn new(
        memory: Memory,
        entry: Address<Image>,
        sentinel: Address<Image>,
        runs: Runs,
    ) -> Result<Self, SentinelHeld> {
        if memory.holds(sentinel) {
            return Err(SentinelHeld { sentinel });
        }
        let mut registers = Registers::new();
        registers.set(Reg::RA, sentinel.get());
        Ok(Self {
            memory,
            registers,
            pc: entry,
            sentinel,
            runs,
            arrivals: BTreeMap::new(),
        })
    }

    /// The registers, for the entry's arguments.
    pub const fn registers_mut(&mut self) -> &mut Registers {
        &mut self.registers
    }

    /// The memory, as the run left it.
    pub const fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Run until the sentinel, a stop or `budget` instructions.
    pub fn run(&mut self, bus: &mut impl Bus, budget: u64) -> End {
        let mut steps = 0_u64;
        loop {
            if self.pc == self.sentinel {
                return End::Returned {
                    registers: Box::new(self.registers),
                    steps,
                };
            }
            if steps >= budget {
                return End::Stopped {
                    pc: self.pc,
                    stop: Stop::Budget,
                    steps,
                };
            }
            match self.step(bus) {
                Ok(()) => steps = steps.saturating_add(1),
                Err(stop) => {
                    return End::Stopped {
                        pc: self.pc,
                        stop,
                        steps,
                    };
                }
            }
        }
    }

    /// One instruction of the set, as the decoder describes it: its flow,
    /// its access and its computations, each computed by the one
    /// arithmetic of the integer operations. The program counter moves
    /// only when it completes.
    fn step(&mut self, bus: &mut impl Bus) -> Result<(), Stop> {
        let (instruction, length, parcel) = self.fetch()?;
        let pc = self.pc;
        // The next instruction's address is the machine's word, wrapping
        // at 2^32 as RV32's program counter does.
        let next = pc.get().wrapping_add(length);
        // The base and M: `Runs` holds no other extension with semantics,
        // so the decoder gives no other but the base's `unimp` and a trap
        // return, which end below.
        match instruction.extension() {
            None | Some(Extension::M) => {}
            Some(_) => return Err(Stop::Undecoded { parcel }),
        }
        if let Instruction::Wfi = instruction {
            return Err(Stop::Wfi);
        }
        // An instruction reads its sources before it writes: they are
        // read from the registers as they stood at its start.
        let registers = self.registers;
        let r = |register| registers.read(register);
        match instruction.flow() {
            // `unimp` is the encoding defined illegal: it ends as every
            // parcel outside the set ends.
            Flow::Trap(DecodedTrap::Illegal) => return Err(Stop::Undecoded { parcel }),
            Flow::Trap(DecodedTrap::EnvironmentCall) => return Err(Stop::Trap(Trap::Ecall)),
            Flow::Trap(DecodedTrap::Breakpoint) => return Err(Stop::Trap(Trap::Ebreak)),
            Flow::TrapReturn(trap_return) => return Err(Stop::TrapReturn(trap_return)),
            Flow::Jump { target, link } => {
                // The target is computed as a register value, wrapping as
                // RV32 does, and is an address where it is taken.
                let target = match target {
                    Target::Direct { offset } => pc.get().wrapping_add(offset.as_u32()),
                    Target::Indirect { base, offset } => {
                        r(base)?.wrapping_add(offset.as_u32()) & !1
                    }
                };
                return self.transfer(
                    Address::new(target),
                    link.written().unwrap_or(Reg::ZERO),
                    next,
                    bus,
                );
            }
            Flow::Return { through } => {
                return self.transfer(Address::new(r(through)? & !1), Reg::ZERO, next, bus);
            }
            Flow::Branch {
                comparison,
                left,
                right,
                offset,
            } => {
                self.pc = Address::new(if comparison.evaluate(r(left)?, r(right)?) {
                    pc.get().wrapping_add(offset.as_u32())
                } else {
                    next
                });
                return Ok(());
            }
            Flow::Next => {}
        }
        match instruction.memory() {
            Accesses::None => {}
            Accesses::Access(Access {
                base,
                displacement,
                kind,
            }) => {
                // The base register's word and the displacement, wrapping:
                // the access's address.
                let address = Address::new(r(base)?.wrapping_add(displacement.cast_unsigned()));
                match kind {
                    AccessKind::Load {
                        into: Register::Integer(dest),
                        width,
                    } => {
                        let value = self.load(address, Width::of(width.width()), dest, bus)?;
                        let value = match width {
                            LoadWidth::Byte(Extend::Sign) => base::extend(value, Width::Byte),
                            LoadWidth::Half(Extend::Sign) => base::extend(value, Width::Half),
                            LoadWidth::Byte(Extend::Zero)
                            | LoadWidth::Half(Extend::Zero)
                            | LoadWidth::Word => value,
                        };
                        self.registers.set(dest, value);
                    }
                    AccessKind::Store {
                        from: Register::Integer(src),
                        width,
                    } => self.store(address, Width::of(width), r(src)?, bus)?,
                    // The float file and the A extension's accesses are
                    // not of the set.
                    AccessKind::Load { .. }
                    | AccessKind::Store { .. }
                    | AccessKind::LoadReserved { .. }
                    | AccessKind::StoreConditional { .. }
                    | AccessKind::Atomic { .. } => return Err(Stop::Undecoded { parcel }),
                }
            }
            // Zcmp is not of the set.
            Accesses::Stack(_) => return Err(Stop::Undecoded { parcel }),
        }
        // A fence has no computation: one hart, and its bus sees each
        // access in program order.
        for Computation {
            op,
            dest,
            left,
            right,
        } in instruction.value().computations()
        {
            let input = |input| match input {
                Input::Register(register) => r(register),
                Input::Immediate(value) => Ok(value),
                Input::Pc => Ok(pc.get()),
            };
            let (left, right) = (input(left)?, input(right)?);
            self.registers.set(dest, op.evaluate(left, right));
        }
        self.pc = Address::new(next);
        Ok(())
    }

    /// The instruction at the program counter, its length and its parcel.
    fn fetch(&self) -> Result<(Instruction, u32, u32), Stop> {
        let pc = self.pc;
        if !pc.get().is_multiple_of(2) {
            return Err(Stop::Misaligned {
                address: pc,
                attempt: Attempt::Fetch,
            });
        }
        let low = self.fetch_parcel(pc, Width::Half)?;
        let (parcel, width) = match length(U8::<8>::field_u32::<0>(low).get()) {
            Ok(Length::Bits16) => (low, Width::Half),
            Ok(Length::Bits32) => (self.fetch_parcel(pc, Width::Word)?, Width::Word),
            // Where a longer instruction ends is not the decoder's to guess:
            // its first parcel is what stops.
            Err(LongerThan32Bits) => return Err(Stop::Undecoded { parcel: low }),
        };
        // A half's parcel has its upper bytes zero, past the instruction:
        // `decode` reads only the length the low bits give.
        match decode(&parcel.to_le_bytes(), self.runs.extensions()) {
            Ok(decoded) => Ok((decoded.instruction(), width.bytes(), parcel)),
            Err(_) => Err(Stop::Undecoded { parcel }),
        }
    }

    fn fetch_parcel(&self, pc: Address<Image>, width: Width) -> Result<u32, Stop> {
        match self.memory.fetch(pc, width) {
            Some(Ok(parcel)) => Ok(parcel),
            Some(Err(Fault::NotCode)) => Err(Stop::NotCode { address: pc }),
            Some(Err(Fault::Unmapped(address))) => Err(Stop::Unmapped {
                address,
                attempt: Attempt::Fetch,
            }),
            Some(Err(Fault::ReadOnly | Fault::Unwritten(_))) | None => Err(Stop::Unmapped {
                address: pc,
                attempt: Attempt::Fetch,
            }),
        }
    }
}

/// `address` aligned to `width`, or the stop that names it.
fn aligned(address: Address<Image>, width: Width, attempt: Attempt) -> Result<(), Stop> {
    if address.get().is_multiple_of(width.bytes()) {
        Ok(())
    } else {
        Err(Stop::Misaligned { address, attempt })
    }
}
