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
pub use oer_tools_analysis_riscv_decode::{Inst, Reg};

use memory::Fault;
use oer_tools_analysis_riscv_decode::{Extensions, Instruction, decode};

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

/// What the machine reaches outside its own memory: every address no
/// segment holds, and each transfer of control, which it may take.
pub trait Bus {
    /// A load of `width` at `address`, by the instruction at `pc`.
    fn load(&mut self, address: u32, width: Width, pc: u32) -> Loaded;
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
    Outside(Inst),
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
            Instruction::Base(inst) => self.execute(inst, next, bus),
            Instruction::Unimp | Instruction::Extension(_) | Instruction::Float(_) => {
                Err(Stop::Undecoded { parcel })
            }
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

    fn load(&self, address: u32, width: Width, bus: &mut impl Bus) -> Result<u32, Stop> {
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
            None => match bus.load(address, width, self.pc) {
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

    #[expect(
        clippy::too_many_lines,
        reason = "one arm an instruction of the set, as the ISA lists them"
    )]
    fn execute(&mut self, inst: Inst, next: u32, bus: &mut impl Bus) -> Result<(), Stop> {
        let pc = self.pc;
        // An instruction reads its sources before it writes: they are
        // read from the registers as they stood at its start.
        let registers = self.registers;
        let r = |register| registers.read(register);
        let mut then = next;
        match inst {
            Inst::Lui { uimm, dest } => self.registers.set(dest, uimm.as_u32()),
            Inst::Auipc { uimm, dest } => self.registers.set(dest, pc.wrapping_add(uimm.as_u32())),
            Inst::Jal { offset, dest } => {
                return self.transfer(pc.wrapping_add(offset.as_u32()), dest, next, bus);
            }
            Inst::Jalr { offset, base, dest } => {
                let target = r(base)?.wrapping_add(offset.as_u32()) & !1;
                return self.transfer(target, dest, next, bus);
            }
            Inst::Beq { offset, src1, src2 } => {
                if r(src1)? == r(src2)? {
                    then = pc.wrapping_add(offset.as_u32());
                }
            }
            Inst::Bne { offset, src1, src2 } => {
                if r(src1)? != r(src2)? {
                    then = pc.wrapping_add(offset.as_u32());
                }
            }
            Inst::Blt { offset, src1, src2 } => {
                if r(src1)?.cast_signed() < r(src2)?.cast_signed() {
                    then = pc.wrapping_add(offset.as_u32());
                }
            }
            Inst::Bge { offset, src1, src2 } => {
                if r(src1)?.cast_signed() >= r(src2)?.cast_signed() {
                    then = pc.wrapping_add(offset.as_u32());
                }
            }
            Inst::Bltu { offset, src1, src2 } => {
                if r(src1)? < r(src2)? {
                    then = pc.wrapping_add(offset.as_u32());
                }
            }
            Inst::Bgeu { offset, src1, src2 } => {
                if r(src1)? >= r(src2)? {
                    then = pc.wrapping_add(offset.as_u32());
                }
            }
            Inst::Lb { offset, dest, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let byte = self.load(address, Width::Byte, bus)?;
                self.registers.set(dest, extend(byte, Width::Byte));
            }
            Inst::Lbu { offset, dest, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let byte = self.load(address, Width::Byte, bus)?;
                self.registers.set(dest, byte);
            }
            Inst::Lh { offset, dest, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let half = self.load(address, Width::Half, bus)?;
                self.registers.set(dest, extend(half, Width::Half));
            }
            Inst::Lhu { offset, dest, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let half = self.load(address, Width::Half, bus)?;
                self.registers.set(dest, half);
            }
            Inst::Lw { offset, dest, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let word = self.load(address, Width::Word, bus)?;
                self.registers.set(dest, word);
            }
            Inst::Sb { offset, src, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let value = r(src)?;
                self.store(address, Width::Byte, value, bus)?;
            }
            Inst::Sh { offset, src, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let value = r(src)?;
                self.store(address, Width::Half, value, bus)?;
            }
            Inst::Sw { offset, src, base } => {
                let address = r(base)?.wrapping_add(offset.as_u32());
                let value = r(src)?;
                self.store(address, Width::Word, value, bus)?;
            }
            Inst::Addi { imm, dest, src1 } => {
                let value = r(src1)?.wrapping_add(imm.as_u32());
                self.registers.set(dest, value);
            }
            Inst::Slti { imm, dest, src1 } => {
                let value = u32::from(r(src1)?.cast_signed() < imm.as_i32());
                self.registers.set(dest, value);
            }
            Inst::Sltiu { imm, dest, src1 } => {
                let value = u32::from(r(src1)? < imm.as_u32());
                self.registers.set(dest, value);
            }
            Inst::Xori { imm, dest, src1 } => {
                let value = r(src1)? ^ imm.as_u32();
                self.registers.set(dest, value);
            }
            Inst::Ori { imm, dest, src1 } => {
                let value = r(src1)? | imm.as_u32();
                self.registers.set(dest, value);
            }
            Inst::Andi { imm, dest, src1 } => {
                let value = r(src1)? & imm.as_u32();
                self.registers.set(dest, value);
            }
            Inst::Slli { imm, dest, src1 } => {
                let shift = shamt(inst, imm.as_u32())?;
                let value = r(src1)? << shift;
                self.registers.set(dest, value);
            }
            Inst::Srli { imm, dest, src1 } => {
                let shift = shamt(inst, imm.as_u32())?;
                let value = r(src1)? >> shift;
                self.registers.set(dest, value);
            }
            Inst::Srai { imm, dest, src1 } => {
                let shift = shamt(inst, imm.as_u32())?;
                let value = (r(src1)?.cast_signed() >> shift).cast_unsigned();
                self.registers.set(dest, value);
            }
            Inst::Add { dest, src1, src2 } => {
                let value = r(src1)?.wrapping_add(r(src2)?);
                self.registers.set(dest, value);
            }
            Inst::Sub { dest, src1, src2 } => {
                let value = r(src1)?.wrapping_sub(r(src2)?);
                self.registers.set(dest, value);
            }
            Inst::Sll { dest, src1, src2 } => {
                let value = r(src1)?.wrapping_shl(r(src2)?);
                self.registers.set(dest, value);
            }
            Inst::Slt { dest, src1, src2 } => {
                let value = u32::from(r(src1)?.cast_signed() < r(src2)?.cast_signed());
                self.registers.set(dest, value);
            }
            Inst::Sltu { dest, src1, src2 } => {
                let value = u32::from(r(src1)? < r(src2)?);
                self.registers.set(dest, value);
            }
            Inst::Xor { dest, src1, src2 } => {
                let value = r(src1)? ^ r(src2)?;
                self.registers.set(dest, value);
            }
            Inst::Srl { dest, src1, src2 } => {
                let value = r(src1)?.wrapping_shr(r(src2)?);
                self.registers.set(dest, value);
            }
            Inst::Sra { dest, src1, src2 } => {
                let value = r(src1)?
                    .cast_signed()
                    .wrapping_shr(r(src2)?)
                    .cast_unsigned();
                self.registers.set(dest, value);
            }
            Inst::Or { dest, src1, src2 } => {
                let value = r(src1)? | r(src2)?;
                self.registers.set(dest, value);
            }
            Inst::And { dest, src1, src2 } => {
                let value = r(src1)? & r(src2)?;
                self.registers.set(dest, value);
            }
            Inst::Mul { dest, src1, src2 } => {
                let value = r(src1)?.wrapping_mul(r(src2)?);
                self.registers.set(dest, value);
            }
            Inst::Mulh { dest, src1, src2 } => {
                let product = i64::from(r(src1)?.cast_signed())
                    .wrapping_mul(i64::from(r(src2)?.cast_signed()));
                self.registers.set(dest, high(product.cast_unsigned()));
            }
            Inst::Mulhsu { dest, src1, src2 } => {
                let product = i64::from(r(src1)?.cast_signed()).wrapping_mul(i64::from(r(src2)?));
                self.registers.set(dest, high(product.cast_unsigned()));
            }
            Inst::Mulhu { dest, src1, src2 } => {
                let product = u64::from(r(src1)?).wrapping_mul(u64::from(r(src2)?));
                self.registers.set(dest, high(product));
            }
            Inst::Div { dest, src1, src2 } => {
                let (dividend, divisor) = (r(src1)?, r(src2)?);
                // ISA, M: by zero all ones; MIN by -1 overflows to MIN.
                let value = match divisor {
                    0 => u32::MAX,
                    _ => dividend
                        .cast_signed()
                        .checked_div(divisor.cast_signed())
                        .map_or(dividend, i32::cast_unsigned),
                };
                self.registers.set(dest, value);
            }
            Inst::Divu { dest, src1, src2 } => {
                let value = r(src1)?.checked_div(r(src2)?).unwrap_or(u32::MAX);
                self.registers.set(dest, value);
            }
            Inst::Rem { dest, src1, src2 } => {
                let (dividend, divisor) = (r(src1)?, r(src2)?);
                // ISA, M: by zero the dividend; MIN by -1 leaves zero.
                let value = match divisor {
                    0 => dividend,
                    _ => dividend
                        .cast_signed()
                        .checked_rem(divisor.cast_signed())
                        .map_or(0, i32::cast_unsigned),
                };
                self.registers.set(dest, value);
            }
            Inst::Remu { dest, src1, src2 } => {
                let dividend = r(src1)?;
                let value = dividend.checked_rem(r(src2)?).unwrap_or(dividend);
                self.registers.set(dest, value);
            }
            // One hart, and its bus sees each access in program order.
            Inst::Fence { .. } => {}
            _ => return Err(Stop::Outside(inst)),
        }
        self.pc = then;
        Ok(())
    }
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
fn shamt(inst: Inst, amount: u32) -> Result<u32, Stop> {
    if amount < 32 {
        Ok(amount)
    } else {
        Err(Stop::Outside(inst))
    }
}

/// The high word of a 64-bit product.
const fn high(product: u64) -> u32 {
    let [_, _, _, _, a, b, c, d] = product.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}
