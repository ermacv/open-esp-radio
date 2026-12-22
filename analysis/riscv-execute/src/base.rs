//! The base: the integer registers and the machine's accesses and
//! transfers of control.

use crate::memory::Fault;
use crate::{Attempt, Bus, Called, Loaded, Machine, Repeat, Stop, Stored, Width, aligned};
use oer_analysis_riscv_decode::Reg;
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::bits::{U8, U16};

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
        self.0.get(register.get()).copied().flatten()
    }

    /// Set `register` to `value`; a write to `x0` has no effect.
    pub fn set(&mut self, register: Reg, value: u32) {
        if register != Reg::ZERO
            && let Some(place) = self.0.get_mut(register.get())
        {
            *place = Some(value);
        }
    }

    pub(crate) fn read(&self, register: Reg) -> Result<u32, Stop> {
        self.get(register).ok_or(Stop::UnsetRegister {
            register: register.number(),
        })
    }
}

impl Default for Registers {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub(crate) fn load(
        &mut self,
        address: Address<Image>,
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
        aligned(address, width, Attempt::Store)?;
        self.arrivals.clear();
        let value = value & crate::mask(width);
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
    fn arrive(&mut self, address: Address<Image>, dest: Reg) -> Repeat {
        let mut registers = self.registers;
        if let Some(place) = registers.0.get_mut(dest.get())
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
    pub(crate) fn transfer(
        &mut self,
        target: Address<Image>,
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
            Called::Taken => self.pc = Address::new(self.registers.read(Reg::RA)?),
            Called::NotTaken => self.pc = target,
        }
        Ok(())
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
