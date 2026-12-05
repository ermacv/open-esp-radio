//! Concrete RV32IMAC execution of one function: a machine that fetches
//! from typed memory segments, decodes with
//! `oer-tools-analysis-riscv-decode` and runs each instruction as the
//! unprivileged ISA defines it, over a [`Bus`] its user owns for every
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

mod memory;
#[cfg(test)]
mod tests;

pub use memory::{Contents, Layout, Memory, Segment};
pub use oer_tools_analysis_riscv_decode::{Base, Instruction, Multiply, Reg};

use memory::Fault;
use oer_tools_analysis_riscv_decode::{Extensions, Imm, decode};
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
    fn load(&mut self, address: u32, width: Width, pc: u32, repeat: Repeat) -> Loaded;
    /// A store of the low `width` bytes of `value` at `address`, by the
    /// instruction at `pc`.
    fn store(&mut self, address: u32, width: Width, value: u32, pc: u32) -> Stored;
    /// A jump or a call to `target`, its link already written: the bus
    /// takes it or leaves it to the code.
    fn call(&mut self, target: u32, registers: &mut Registers) -> Called;
}

/// The integer registers: `x0` is zero, every other is set by the entry or
/// by the code before it is read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Registers([Option<u32>; 32]);

impl Registers {
    /// Every register unset but `x0`.
    pub const fn new() -> Self {
        let mut registers = [None; 32];
        registers[0] = Some(0);
        Self(registers)
    }

    /// `register`'s value; none if it was never set.
    pub fn get(&self, register: Reg) -> Option<u32> {
        self.0.get(usize::from(register.0)).copied().flatten()
    }

    /// Set `register` to `value`; a write to `x0` has no effect.
    pub fn set(&mut self, register: Reg, value: u32) {
        if register.0 != 0
            && let Some(place) = self.0.get_mut(usize::from(register.0))
        {
            *place = Some(value);
        }
    }

    fn read(&self, register: Reg) -> Result<u32, Stop> {
        self.get(register).ok_or(Stop::UnsetRegister {
            register: register.0,
        })
    }
}

impl Default for Registers {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a run stopped before its return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    /// Neither a segment nor the bus owns `address`.
    Unmapped { address: u32, attempt: Attempt },
    /// An access not aligned to its width.
    Misaligned { address: u32, attempt: Attempt },
    /// A store to code or to constants.
    ReadOnly { address: u32 },
    /// A fetch from a segment that is not code.
    NotCode { address: u32 },
    /// A parcel that is no RV32IMAC instruction: reserved, illegal or of
    /// another extension. The parcel's 16 or 32 bits.
    Undecoded { parcel: u32 },
    /// An instruction decoded but outside the set this machine runs.
    Outside(Instruction),
    /// A read of a stack byte never written.
    UnwrittenStack { address: u32 },
    /// A read of a register the entry did not give and no instruction set.
    UnsetRegister { register: u8 },
    /// The bus owns the address but refused the access's width.
    BusRefused { address: u32, width: Width },
    /// The step budget ran out.
    Budget,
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
    Stopped { pc: u32, stop: Stop, steps: u64 },
}

/// A sentinel that a segment holds: a return there could not be told from
/// a jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SentinelHeld {
    pub sentinel: u32,
}

/// One machine: its memory, its registers and its program counter.
#[derive(Clone, Debug)]
pub struct Machine {
    memory: Memory,
    registers: Registers,
    pc: u32,
    sentinel: u32,
    /// Each bus load's last arrival since the last store or call: its
    /// address and the registers but its destination.
    arrivals: BTreeMap<u32, (u32, Registers)>,
}

impl Machine {
    /// A machine about to run the function at `entry`, which returns to
    /// `sentinel` (`ra`); every other register but `x0` is unset until its
    /// user sets it.
    ///
    /// # Errors
    ///
    /// A segment holds `sentinel`.
    pub fn new(memory: Memory, entry: u32, sentinel: u32) -> Result<Self, SentinelHeld> {
        if memory.holds(sentinel) {
            return Err(SentinelHeld { sentinel });
        }
        let mut registers = Registers::new();
        registers.set(Reg::RA, sentinel);
        Ok(Self {
            memory,
            registers,
            pc: entry,
            sentinel,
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

    /// One instruction: the program counter moves only when it completes.
    fn step(&mut self, bus: &mut impl Bus) -> Result<(), Stop> {
        let (instruction, length, parcel) = self.fetch()?;
        let next = self.pc.wrapping_add(length);
        match instruction {
            Instruction::I(base) => self.execute(base, next, bus),
            Instruction::M(form) => {
                let (dest, value) = multiply(form, &self.registers)?;
                self.registers.set(dest, value);
                self.pc = next;
                Ok(())
            }
            Instruction::A(_) => Err(Stop::Outside(instruction)),
            Instruction::Unimp
            | Instruction::F(_)
            | Instruction::Zicsr(_)
            | Instruction::Zba(_)
            | Instruction::Zbb(_)
            | Instruction::Zbs(_)
            | Instruction::Zcmp(_) => Err(Stop::Undecoded { parcel }),
        }
    }

    /// The instruction at the program counter, its length and its parcel.
    fn fetch(&self) -> Result<(Instruction, u32, u32), Stop> {
        let pc = self.pc;
        if !pc.is_multiple_of(2) {
            return Err(Stop::Misaligned {
                address: pc,
                attempt: Attempt::Fetch,
            });
        }
        let low = self.fetch_parcel(pc, Width::Half)?;
        let (parcel, width) = if low & 0b11 == 0b11 {
            (self.fetch_parcel(pc, Width::Word)?, Width::Word)
        } else {
            (low, Width::Half)
        };
        let bytes = parcel.to_le_bytes();
        let bytes = bytes
            .get(..usize::try_from(width.bytes()).unwrap_or(0))
            .unwrap_or(&[]);
        match decode(bytes, Extensions::RV32IMAC) {
            Some((instruction, length)) => Ok((
                instruction,
                u32::try_from(length).unwrap_or(width.bytes()),
                parcel,
            )),
            None => Err(Stop::Undecoded { parcel }),
        }
    }

    fn fetch_parcel(&self, pc: u32, width: Width) -> Result<u32, Stop> {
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

    fn load(
        &mut self,
        address: u32,
        width: Width,
        dest: Reg,
        bus: &mut impl Bus,
    ) -> Result<u32, Stop> {
        aligned(address, width, Attempt::Load)?;
        match self.memory.load(address, width) {
            Some(Ok(value)) => Ok(value),
            Some(Err(Fault::Unwritten(address))) => Err(Stop::UnwrittenStack { address }),
            Some(Err(Fault::Unmapped(address))) => Err(Stop::Unmapped {
                address,
                attempt: Attempt::Load,
            }),
            Some(Err(Fault::NotCode | Fault::ReadOnly)) => Err(Stop::Unmapped {
                address,
                attempt: Attempt::Load,
            }),
            None => match bus.load(address, width, self.pc, self.arrive(address, dest)) {
                Loaded::Value(value) => Ok(value & width.mask()),
                Loaded::NotMine => Err(Stop::Unmapped {
                    address,
                    attempt: Attempt::Load,
                }),
                Loaded::Refused => Err(Stop::BusRefused { address, width }),
            },
        }
    }

    fn store(
        &mut self,
        address: u32,
        width: Width,
        value: u32,
        bus: &mut impl Bus,
    ) -> Result<(), Stop> {
        aligned(address, width, Attempt::Store)?;
        self.arrivals.clear();
        let value = value & width.mask();
        match self.memory.store(address, width, value) {
            Some(Ok(())) => Ok(()),
            Some(Err(Fault::ReadOnly)) => Err(Stop::ReadOnly { address }),
            Some(Err(Fault::Unmapped(address))) => Err(Stop::Unmapped {
                address,
                attempt: Attempt::Store,
            }),
            Some(Err(Fault::NotCode | Fault::Unwritten(_))) => Err(Stop::Unmapped {
                address,
                attempt: Attempt::Store,
            }),
            None => match bus.store(address, width, value, self.pc) {
                Stored::Done => Ok(()),
                Stored::NotMine => Err(Stop::Unmapped {
                    address,
                    attempt: Attempt::Store,
                }),
                Stored::Refused => Err(Stop::BusRefused { address, width }),
            },
        }
    }

    /// Record the bus load's arrival at the program counter and say whether
    /// it repeats the previous one unchanged.
    fn arrive(&mut self, address: u32, dest: Reg) -> Repeat {
        let mut registers = self.registers;
        if let Some(place) = registers.0.get_mut(usize::from(dest.0))
            && dest != Reg::ZERO
        {
            *place = None;
        }
        let arrival = (address, registers);
        match self.arrivals.insert(self.pc, arrival) {
            Some(previous) if previous == arrival => Repeat::Unchanged,
            Some(_) | None => Repeat::Changed,
        }
    }

    /// A jump to `target` linking `next` into `link`: to the sentinel it
    /// ends the run; the bus may take it, and the run goes on at `ra`.
    fn transfer(
        &mut self,
        target: u32,
        link: Reg,
        next: u32,
        bus: &mut impl Bus,
    ) -> Result<(), Stop> {
        self.registers.set(link, next);
        if link != Reg::ZERO {
            self.arrivals.clear();
        }
        if target == self.sentinel {
            self.pc = target;
            return Ok(());
        }
        match bus.call(target, &mut self.registers) {
            Called::Taken => self.pc = self.registers.read(Reg::RA)?,
            Called::NotTaken => self.pc = target,
        }
        Ok(())
    }

    /// One instruction of the set: control, an access, or a value.
    fn execute(&mut self, inst: Base, next: u32, bus: &mut impl Bus) -> Result<(), Stop> {
        let pc = self.pc;
        // An instruction reads its sources before it writes: they are
        // read from the registers as they stood at its start.
        let registers = self.registers;
        let r = |register| registers.read(register);
        let branch = |taken: bool, offset: Imm| {
            if taken {
                pc.wrapping_add(offset.as_u32())
            } else {
                next
            }
        };
        let then = match inst {
            Base::Jal { offset, dest } => {
                return self.transfer(pc.wrapping_add(offset.as_u32()), dest, next, bus);
            }
            Base::Jalr { offset, base, dest } => {
                let target = r(base)?.wrapping_add(offset.as_u32()) & !1;
                return self.transfer(target, dest, next, bus);
            }
            Base::Beq { offset, src1, src2 } => branch(r(src1)? == r(src2)?, offset),
            Base::Bne { offset, src1, src2 } => branch(r(src1)? != r(src2)?, offset),
            Base::Blt { offset, src1, src2 } => {
                branch(r(src1)?.cast_signed() < r(src2)?.cast_signed(), offset)
            }
            Base::Bge { offset, src1, src2 } => {
                branch(r(src1)?.cast_signed() >= r(src2)?.cast_signed(), offset)
            }
            Base::Bltu { offset, src1, src2 } => branch(r(src1)? < r(src2)?, offset),
            Base::Bgeu { offset, src1, src2 } => branch(r(src1)? >= r(src2)?, offset),
            Base::Lb { offset, dest, base }
            | Base::Lbu { offset, dest, base }
            | Base::Lh { offset, dest, base }
            | Base::Lhu { offset, dest, base }
            | Base::Lw { offset, dest, base } => {
                let (width, signed) = match inst {
                    Base::Lb { .. } => (Width::Byte, true),
                    Base::Lbu { .. } => (Width::Byte, false),
                    Base::Lh { .. } => (Width::Half, true),
                    Base::Lhu { .. } => (Width::Half, false),
                    _ => (Width::Word, false),
                };
                let address = r(base)?.wrapping_add(offset.as_u32());
                let value = self.load(address, width, dest, bus)?;
                let value = if signed { extend(value, width) } else { value };
                self.registers.set(dest, value);
                next
            }
            Base::Sb { offset, src, base }
            | Base::Sh { offset, src, base }
            | Base::Sw { offset, src, base } => {
                let width = match inst {
                    Base::Sb { .. } => Width::Byte,
                    Base::Sh { .. } => Width::Half,
                    _ => Width::Word,
                };
                let address = r(base)?.wrapping_add(offset.as_u32());
                let value = r(src)?;
                self.store(address, width, value, bus)?;
                next
            }
            // One hart, and its bus sees each access in program order.
            Base::Fence { .. } => next,
            _ => {
                let (dest, value) =
                    integer(inst, pc, &registers)?.ok_or(Stop::Outside(Instruction::I(inst)))?;
                self.registers.set(dest, value);
                next
            }
        };
        self.pc = then;
        Ok(())
    }
}

/// The value of an RV32I instruction that writes a register from
/// registers and immediates: its destination and value; none for another.
fn integer(inst: Base, pc: u32, registers: &Registers) -> Result<Option<(Reg, u32)>, Stop> {
    let r = |register| registers.read(register);
    Ok(Some(match inst {
        Base::Lui { uimm, dest } => (dest, uimm.as_u32()),
        Base::Auipc { uimm, dest } => (dest, pc.wrapping_add(uimm.as_u32())),
        Base::Addi { imm, dest, src1 } => (dest, r(src1)?.wrapping_add(imm.as_u32())),
        Base::Slti { imm, dest, src1 } => (dest, u32::from(r(src1)?.cast_signed() < imm.as_i32())),
        Base::Sltiu { imm, dest, src1 } => (dest, u32::from(r(src1)? < imm.as_u32())),
        Base::Xori { imm, dest, src1 } => (dest, r(src1)? ^ imm.as_u32()),
        Base::Ori { imm, dest, src1 } => (dest, r(src1)? | imm.as_u32()),
        Base::Andi { imm, dest, src1 } => (dest, r(src1)? & imm.as_u32()),
        Base::Slli { imm, dest, src1 } => (dest, r(src1)? << shamt(inst, imm.as_u32())?),
        Base::Srli { imm, dest, src1 } => (dest, r(src1)? >> shamt(inst, imm.as_u32())?),
        Base::Srai { imm, dest, src1 } => {
            let shift = shamt(inst, imm.as_u32())?;
            (dest, (r(src1)?.cast_signed() >> shift).cast_unsigned())
        }
        Base::Add { dest, src1, src2 } => (dest, r(src1)?.wrapping_add(r(src2)?)),
        Base::Sub { dest, src1, src2 } => (dest, r(src1)?.wrapping_sub(r(src2)?)),
        Base::Sll { dest, src1, src2 } => (dest, r(src1)?.wrapping_shl(r(src2)?)),
        Base::Slt { dest, src1, src2 } => (
            dest,
            u32::from(r(src1)?.cast_signed() < r(src2)?.cast_signed()),
        ),
        Base::Sltu { dest, src1, src2 } => (dest, u32::from(r(src1)? < r(src2)?)),
        Base::Xor { dest, src1, src2 } => (dest, r(src1)? ^ r(src2)?),
        Base::Srl { dest, src1, src2 } => (dest, r(src1)?.wrapping_shr(r(src2)?)),
        Base::Sra { dest, src1, src2 } => {
            let value = r(src1)?.cast_signed().wrapping_shr(r(src2)?);
            (dest, value.cast_unsigned())
        }
        Base::Or { dest, src1, src2 } => (dest, r(src1)? | r(src2)?),
        Base::And { dest, src1, src2 } => (dest, r(src1)? & r(src2)?),
        _ => return Ok(None),
    }))
}

/// The value of an M-extension instruction: its destination and value.
fn multiply(inst: Multiply, registers: &Registers) -> Result<(Reg, u32), Stop> {
    let r = |register| registers.read(register);
    let signed = |register| r(register).map(|value| i64::from(value.cast_signed()));
    Ok(match inst {
        Multiply::Mul { dest, src1, src2 } => (dest, r(src1)?.wrapping_mul(r(src2)?)),
        Multiply::Mulh { dest, src1, src2 } => {
            let product = signed(src1)?.wrapping_mul(signed(src2)?);
            (dest, high(product.cast_unsigned()))
        }
        Multiply::Mulhsu { dest, src1, src2 } => {
            let product = signed(src1)?.wrapping_mul(i64::from(r(src2)?));
            (dest, high(product.cast_unsigned()))
        }
        Multiply::Mulhu { dest, src1, src2 } => {
            let product = u64::from(r(src1)?).wrapping_mul(u64::from(r(src2)?));
            (dest, high(product))
        }
        Multiply::Div { dest, src1, src2 } => {
            let (dividend, divisor) = (r(src1)?, r(src2)?);
            // ISA, M: by zero all ones; MIN by -1 overflows to MIN.
            let value = match divisor {
                0 => u32::MAX,
                _ => dividend
                    .cast_signed()
                    .checked_div(divisor.cast_signed())
                    .map_or(dividend, i32::cast_unsigned),
            };
            (dest, value)
        }
        Multiply::Divu { dest, src1, src2 } => {
            (dest, r(src1)?.checked_div(r(src2)?).unwrap_or(u32::MAX))
        }
        Multiply::Rem { dest, src1, src2 } => {
            let (dividend, divisor) = (r(src1)?, r(src2)?);
            // ISA, M: by zero the dividend; MIN by -1 leaves zero.
            let value = match divisor {
                0 => dividend,
                _ => dividend
                    .cast_signed()
                    .checked_rem(divisor.cast_signed())
                    .map_or(0, i32::cast_unsigned),
            };
            (dest, value)
        }
        Multiply::Remu { dest, src1, src2 } => {
            let dividend = r(src1)?;
            (dest, dividend.checked_rem(r(src2)?).unwrap_or(dividend))
        }
    })
}

/// `address` aligned to `width`, or the stop that names it.
fn aligned(address: u32, width: Width, attempt: Attempt) -> Result<(), Stop> {
    if address.is_multiple_of(width.bytes()) {
        Ok(())
    } else {
        Err(Stop::Misaligned { address, attempt })
    }
}

/// `value`'s low `width` bytes, sign-extended.
const fn extend(value: u32, width: Width) -> u32 {
    let [low, next, _, _] = value.to_le_bytes();
    match width {
        Width::Byte => (low.cast_signed() as i32).cast_unsigned(),
        Width::Half => (i16::from_le_bytes([low, next]) as i32).cast_unsigned(),
        Width::Word => value,
    }
}

/// An immediate shift's amount: RV32 shifts by 0 to 31.
fn shamt(inst: Base, amount: u32) -> Result<u32, Stop> {
    if amount < 32 {
        Ok(amount)
    } else {
        Err(Stop::Outside(Instruction::I(inst)))
    }
}

/// The high word of a 64-bit product.
const fn high(product: u64) -> u32 {
    let [_, _, _, _, a, b, c, d] = product.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}
