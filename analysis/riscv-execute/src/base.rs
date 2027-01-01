//! The base: the integer registers and the machine's accesses and
//! transfers of control.

use crate::memory::Fault;
use crate::runs::Misaligned;
use crate::{Attempt, Bus, Called, Loaded, Machine, Repeat, Stop, Stored, Went, Width, aligned};
use oer_analysis_riscv_decode::{FReg, Reg, Register};
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::bits::{U8, U16};

/// The registers of both files: `x0` is zero, every other is set by the entry or
/// by the code before it is read. A float register holds its word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Registers(Integers, [Option<u32>; 32]);

/// The integer registers alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Integers([Option<u32>; 32]);

impl Integers {
    pub(crate) fn read(&self, register: Reg) -> Result<u32, Stop> {
        self.0
            .get(register.get())
            .copied()
            .flatten()
            .ok_or(Stop::UnsetRegister {
                register: register.number(),
            })
    }
}

impl Registers {
    /// Every register unset but `x0`.
    pub const fn new() -> Self {
        let mut registers = [None; 32];
        registers[0] = Some(0);
        Self(Integers(registers), [None; 32])
    }

    /// `register`'s value; none if it was never set.
    pub fn get(&self, register: Reg) -> Option<u32> {
        self.0.0.get(register.get()).copied().flatten()
    }

    /// Set `register` to `value`; a write to `x0` has no effect.
    pub fn set(&mut self, register: Reg, value: u32) {
        if register != Reg::ZERO
            && let Some(place) = self.0.0.get_mut(register.get())
        {
            *place = Some(value);
        }
    }

    /// The word of float `register`; none if it was never set.
    pub fn get_float(&self, register: FReg) -> Option<u32> {
        self.1
            .get(usize::from(register.number()))
            .copied()
            .flatten()
    }

    /// Set float `register` to `word`.
    pub fn set_float(&mut self, register: FReg, word: u32) {
        if let Some(place) = self.1.get_mut(usize::from(register.number())) {
            *place = Some(word);
        }
    }

    pub(crate) fn read_float(&self, register: FReg) -> Result<u32, Stop> {
        self.get_float(register).ok_or(Stop::UnsetFloat {
            register: register.number(),
        })
    }

    pub(crate) fn read(&self, register: Reg) -> Result<u32, Stop> {
        self.0.read(register)
    }
}

impl Default for Registers {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    /// Whether this machine reaches a value of `width` at `address`: a misaligned one only in
    /// memory, its own or the bus's, and only as a hart that does so.
    fn reachable(
        &self,
        address: Address<Image>,
        width: Width,
        attempt: Attempt,
        bus: &impl Bus,
    ) -> Result<(), Stop> {
        if address.get().is_multiple_of(u32::from(width.bytes())) {
            return Ok(());
        }
        match self.runs.misaligned() {
            Misaligned::Runs if self.memory.holds(address) || bus.is_memory(address) => Ok(()),
            Misaligned::Runs | Misaligned::Stops => aligned(address, width, attempt),
        }
    }

    pub(crate) fn load(
        &mut self,
        address: Address<Image>,
        width: Width,
        dest: Register,
        bus: &mut impl Bus,
    ) -> Result<u32, Stop> {
        self.reachable(address, width, Attempt::Load, bus)?;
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
                Loaded::Value(value) => Ok(value & crate::mask(width)),
                Loaded::NotMine => Err(Stop::Unmapped {
                    address,
                    attempt: Attempt::Load,
                }),
                Loaded::Refused => Err(Stop::BusRefused { address, width }),
            },
        }
    }

    pub(crate) fn store(
        &mut self,
        address: Address<Image>,
        width: Width,
        value: u32,
        bus: &mut impl Bus,
    ) -> Result<(), Stop> {
        self.reachable(address, width, Attempt::Store, bus)?;
        self.arrivals.clear();
        let value = value & crate::mask(width);
        match self.memory.store(address, width, value) {
            Some(Ok(())) => {
                self.instructions.written(address, width.bytes().into());
                Ok(())
            }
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
    fn arrive(&mut self, address: Address<Image>, dest: Register) -> Repeat {
        let mut registers = self.registers;
        let place = match dest {
            Register::Integer(Reg::ZERO) => None,
            Register::Integer(dest) => registers.0.0.get_mut(dest.get()),
            Register::Float(dest) => registers.1.get_mut(usize::from(dest.number())),
        };
        if let Some(place) = place {
            *place = None;
        }
        let arrival = (address, registers);
        match self.arrivals.insert(self.pc, arrival) {
            Some(previous) if previous == arrival => Repeat::Unchanged,
            Some(_) => Repeat::Moved,
            None => Repeat::Changed,
        }
    }

    /// A jump to `target` linking `next` into `link`: to the sentinel it
    /// ends the run; the bus may take it, and the run goes on at `ra`.
    pub(crate) fn transfer(
        &mut self,
        target: Address<Image>,
        link: Reg,
        next: u32,
        bus: &mut impl Bus,
    ) -> Result<Went, Stop> {
        self.registers.set(link, next);
        if link != Reg::ZERO {
            self.arrivals.clear();
        }
        if target == self.sentinel {
            self.pc = target;
            return Ok(Went::On);
        }
        match bus.call(target, &mut self.registers) {
            Called::Taken => self.pc = Address::new(self.registers.read(Reg::RA)?),
            Called::NotTaken => self.pc = target,
            Called::Paused => {
                self.pc = target;
                return Ok(Went::ToAPause);
            }
        }
        Ok(Went::On)
    }
}

/// `value`'s low `width` bytes, sign-extended.
pub(crate) const fn extend(value: u32, width: Width) -> u32 {
    match width {
        Width::Byte => (U8::<8>::field_u32::<0>(value).get().cast_signed() as i32).cast_unsigned(),
        Width::Half => {
            (U16::<16>::field_u32::<0>(value).get().cast_signed() as i32).cast_unsigned()
        }
        Width::Word => value,
    }
}
