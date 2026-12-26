//! Zcmp's stack forms: the list of a frame, a word a register.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/zc.html>, "Zcmp".

use crate::{Attempt, Bus, Machine, Stop, Watch, Width};
use oer_analysis_riscv_decode::{Direction, Reg, Register, StackAccess, list_registers};
use oer_portable_values_address_space::Address;

impl Machine {
    /// Store or load the list from the frame's top down. `sp` is moved by the
    /// form's own computation.
    pub(crate) fn stack(
        &mut self,
        StackAccess {
            list,
            adjustment,
            direction,
        }: StackAccess,
        bus: &mut impl Bus,
        watch: &mut impl Watch,
    ) -> Result<(), Stop> {
        let sp = self.registers.read(Reg::SP)?;
        let mut at = match direction {
            Direction::Push => sp,
            Direction::Pop => sp.wrapping_add(adjustment),
        };
        for register in list_registers(list) {
            at = at.wrapping_sub(4);
            let address = Address::new(at);
            match direction {
                Direction::Push => {
                    watch.touches(Attempt::Store, address, 4);
                    let value = self.registers.read(register)?;
                    self.store(address, Width::Word, value, bus)?;
                }
                Direction::Pop => {
                    watch.touches(Attempt::Load, address, 4);
                    let value =
                        self.load(address, Width::Word, Register::Integer(register), bus)?;
                    self.registers.set(register, value);
                }
            }
        }
        Ok(())
    }
}
