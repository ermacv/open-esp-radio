//! The base: the integer registers and RV32I's control, accesses and
//! values.

use crate::memory::Fault;
use crate::{Attempt, Bus, Called, Loaded, Machine, Repeat, Stop, Stored, Trap, Width, aligned};
use oer_tools_analysis_riscv_decode::{Base, Imm, Reg};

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

    pub(crate) fn read(&self, register: Reg) -> Result<u32, Stop> {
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

impl Machine {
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
    pub(crate) fn execute(
        &mut self,
        inst: Base,
        next: u32,
        parcel: u32,
        bus: &mut impl Bus,
    ) -> Result<(), Stop> {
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
            Base::Ecall => return Err(Stop::Trap(Trap::Ecall)),
            Base::Ebreak => return Err(Stop::Trap(Trap::Ebreak)),
            Base::Lui { .. }
            | Base::Auipc { .. }
            | Base::Addi { .. }
            | Base::Slti { .. }
            | Base::Sltiu { .. }
            | Base::Xori { .. }
            | Base::Ori { .. }
            | Base::Andi { .. }
            | Base::Slli { .. }
            | Base::Srli { .. }
            | Base::Srai { .. }
            | Base::Add { .. }
            | Base::Sub { .. }
            | Base::Sll { .. }
            | Base::Slt { .. }
            | Base::Sltu { .. }
            | Base::Xor { .. }
            | Base::Srl { .. }
            | Base::Sra { .. }
            | Base::Or { .. }
            | Base::And { .. } => {
                let (dest, value) = integer(inst, pc, parcel, &registers)?;
                self.registers.set(dest, value);
                next
            }
        };
        self.pc = then;
        Ok(())
    }
}

/// The value of an RV32I instruction that writes a register from
/// registers and immediates: its destination and value. `execute` hands it
/// those forms alone and takes every other form itself.
fn integer(inst: Base, pc: u32, parcel: u32, registers: &Registers) -> Result<(Reg, u32), Stop> {
    let r = |register| registers.read(register);
    let shamt = |amount: Imm| shamt(amount.as_u32(), parcel);
    Ok(match inst {
        Base::Lui { uimm, dest } => (dest, uimm.as_u32()),
        Base::Auipc { uimm, dest } => (dest, pc.wrapping_add(uimm.as_u32())),
        Base::Addi { imm, dest, src1 } => (dest, r(src1)?.wrapping_add(imm.as_u32())),
        Base::Slti { imm, dest, src1 } => (dest, u32::from(r(src1)?.cast_signed() < imm.as_i32())),
        Base::Sltiu { imm, dest, src1 } => (dest, u32::from(r(src1)? < imm.as_u32())),
        Base::Xori { imm, dest, src1 } => (dest, r(src1)? ^ imm.as_u32()),
        Base::Ori { imm, dest, src1 } => (dest, r(src1)? | imm.as_u32()),
        Base::Andi { imm, dest, src1 } => (dest, r(src1)? & imm.as_u32()),
        Base::Slli { imm, dest, src1 } => (dest, r(src1)? << shamt(imm)?),
        Base::Srli { imm, dest, src1 } => (dest, r(src1)? >> shamt(imm)?),
        Base::Srai { imm, dest, src1 } => {
            let shift = shamt(imm)?;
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
        // The forms `execute` takes itself.
        _ => return Err(Stop::Undecoded { parcel }),
    })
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

/// An immediate shift's amount: RV32 shifts by 0 to 31. A larger one is
/// RV64's form, which the decoder does not give for RV32; its type admits
/// it, so it ends as a parcel outside the set.
pub(crate) const fn shamt(amount: u32, parcel: u32) -> Result<u32, Stop> {
    if amount < 32 {
        Ok(amount)
    } else {
        Err(Stop::Undecoded { parcel })
    }
}
