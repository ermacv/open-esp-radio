#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Espressif's ECC accelerator on the curve P-256: one calculation at a time
//! over memories the CPU loads and reads. The unit names no chip: a chip's
//! register model makes the instance a type and binds what
//! [`registers::Outputs`] asks of it.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`): each
//!   register's fields and each division's type with its accessors.
//! - [`Accelerator`] has the atoms of a calculation: the hold against the
//!   ECDSA block, a memory's number, the two ways to run one, what the
//!   hardware answers and the erasure. Their order, the wait and what to do
//!   when a calculation does not end are a driver's.
//! - [`Done`] is the interrupt handler's.
//!
//! # Whose the end of a calculation is
//!
//! The raw status tells the end, and `START` does not: it reads what was
//! written into it (`HW718_S31_ECC_20261222`). A calculation of milliseconds
//! ends in the interrupt, whose handler clears the status ([`Raising`]). One of
//! some microseconds is polled, and who polls it clears the status
//! ([`Polled`]). Both words are reached by both, the handler's and the
//! driver's; that the two never clear one end is held by their types:
//!
//! - the enable is on as long as a [`Raising`] lives and never else, so the
//!   handler runs for no other calculation;
//! - both borrow the accelerator, so neither begins while the other lives:
//!
//! ```compile_fail,E0499
//! # use oer_ip_espressif_ecc_block::{Accelerator, Calculation};
//! # use oer_portable_machine_mmio::Host;
//! fn both(accelerator: &mut Accelerator<'_, Host<'_>>, calculation: Calculation) {
//!     let raising = accelerator.raise(calculation);
//!     let _polled = accelerator.poll(calculation);
//!     drop(raising);
//! }
//! ```
//!
//! - the driver clears the status only as it begins one of them.
//!
//! The handler cannot start a calculation or read a memory:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_ecc_block::{Calculation, Done};
//! # use oer_portable_machine_mmio::Host;
//! fn start(mut done: Done<'_, Host<'_>>, calculation: Calculation) {
//!     done.poll(calculation);
//! }
//! ```

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, InterruptSource, Placement, SourceNumber};
use oer_portable_values_bounded::Index;

pub use registers::conf::{ModBase, SecurityMode, VerificationResult, WorkMode};
use registers::{
    Engine, Outputs, Status,
    conf::{ClkEn, KeyLength, MemClockGateForceOn, Reset, Start, Whole},
    free::Free,
    int_ena::CalcDoneIntEna,
};

/// The registers and the divisions, rendered from the unit's facts.
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;

/// Words of a number of P-256.
///
/// SOURCE: `TRM_S31_V02_ECC`, 14.3.5: eight words of a 256-bit number.
pub const WORDS: usize = 8;

/// A number of P-256 as the memories hold it, the least significant word
/// first.
pub type Number = [u32; WORDS];

/// A memory of the accelerator. What a work mode reads and where it answers
/// is the generated mode's description.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Memory {
    K,
    Px,
    Py,
    Qx,
    Qy,
    Qz,
}

impl Memory {
    /// Every one of them.
    pub const ALL: [Self; 6] = [Self::K, Self::Px, Self::Py, Self::Qx, Self::Qy, Self::Qz];
}

/// What the accelerator is to calculate, on P-256.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Calculation {
    pub work: WorkMode,
    /// The modulus of a modular work mode; the others do not read it.
    pub base: ModBase,
    pub security: SecurityMode,
}

impl Calculation {
    /// The configuration word of this calculation, with `start`. The block's
    /// own reset is never asked: it ends no calculation
    /// (`HW718_S31_ECC_20261222`).
    const fn word(self, start: Start) -> Whole {
        Whole {
            start,
            reset: Reset::None,
            key_length: KeyLength::P256,
            mod_base: self.base,
            work_mode: self.work,
            security_mode: self.security,
            clk_en: ClkEn::Gated,
            mem_clock_gate_force_on: MemClockGateForceOn::Gated,
        }
    }
}

/// The driver's part of the accelerator, with the status it shares with the
/// interrupt's handler.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Accelerator<'s, P: Placement> {
    words: Engine<P>,
    status: &'s Status<P>,
}

/// The interrupt handler's part: it clears the status of a [`Raising`].
#[must_use = "bind it, or no end of a calculation is told"]
pub struct Done<'s, P: Placement> {
    status: &'s Status<P>,
}

impl<I: Outputs> InterruptSource for Done<'_, At<I>> {
    const SOURCE: SourceNumber = <Status<At<I>> as InterruptSource>::SOURCE;
}

impl<P: Placement> Done<'_, P> {
    /// Clear the end of the calculation that raised the interrupt.
    pub fn acknowledge(&mut self) {
        self.status.trigger_int_clr_calc_done_int_clr();
    }
}

/// The accelerator's two parts over its words. It writes nothing: the block
/// may have no clock yet, and its reset leaves the interrupt off.
pub const fn split<P: Placement>(
    words: Engine<P>,
    status: &Status<P>,
) -> (Accelerator<'_, P>, Done<'_, P>) {
    (Accelerator { words, status }, Done { status })
}

/// A calculation whose end is the interrupt. Its destructor turns the
/// interrupt off: it does not end a calculation that still runs, which the
/// block's reset does.
#[must_use = "the interrupt is enabled as long as this lives"]
pub struct Raising<'a, 's, P: Placement> {
    accelerator: &'a mut Accelerator<'s, P>,
}

impl<P: Placement> Drop for Raising<'_, '_, P> {
    fn drop(&mut self) {
        self.accelerator.set_enable(CalcDoneIntEna::Disabled);
    }
}

/// What its holder does to the memories and asks once the end was told. It
/// begins no other calculation.
impl<P: Placement> Raising<'_, '_, P> {
    /// Whether the raw status stands: an end the handler did not clear.
    pub fn is_untold(&self) -> bool {
        self.accelerator.is_raised()
    }

    /// [`Accelerator::verdict`].
    pub fn verdict(&self) -> VerificationResult {
        self.accelerator.verdict()
    }

    /// [`Accelerator::read`].
    pub fn read(&self, memory: Memory, number: &mut Number) {
        self.accelerator.read(memory, number);
    }

    /// [`Accelerator::erase`].
    pub fn erase(&mut self) {
        self.accelerator.erase();
    }
}

/// A calculation whose end is polled, the interrupt off.
#[must_use = "poll it to its end"]
pub struct Polled<'a, 's, P: Placement> {
    accelerator: &'a Accelerator<'s, P>,
}

impl<P: Placement> Polled<'_, '_, P> {
    /// Whether it ended.
    pub fn is_ended(&self) -> bool {
        self.accelerator.is_raised()
    }
}

impl<'s, P: Placement> Accelerator<'s, P> {
    /// Hold the accelerator: the ECDSA block takes it from no calculation.
    pub fn hold(&mut self) {
        self.words.modify_free(|word| {
            word.set_free(Free::Held);
        });
    }

    fn is_raised(&self) -> bool {
        self.status.read_int_raw().calc_done_int_raw()
    }

    fn set_enable(&mut self, enable: CalcDoneIntEna) {
        self.words.modify_int_ena(|word| {
            word.set_calc_done_int_ena(enable);
        });
    }

    /// Run `calculation`, on P-256, over what the memories hold; its end
    /// raises the interrupt.
    pub fn raise(&mut self, calculation: Calculation) -> Raising<'_, 's, P> {
        self.clear();
        self.set_enable(CalcDoneIntEna::Enabled);
        self.start(calculation);
        Raising { accelerator: self }
    }

    /// Run `calculation`, on P-256, over what the memories hold; its end is
    /// polled.
    pub fn poll(&mut self, calculation: Calculation) -> Polled<'_, 's, P> {
        self.clear();
        self.start(calculation);
        Polled { accelerator: self }
    }

    /// Clear the status an earlier calculation left. The interrupt is off: no
    /// [`Raising`] lives, as it borrows the accelerator.
    fn clear(&self) {
        self.status.trigger_int_clr_calc_done_int_clr();
    }

    /// Select `calculation` with no start, then start it. The block runs
    /// nothing meanwhile.
    ///
    /// SOURCE: `ESP_IDF_4D80C1B2_S31_ECC_LL`, `ecc_ll_start_calc`: the
    /// configured word with its start, in a store of its own.
    fn start(&mut self, calculation: Calculation) {
        self.words.store_conf(calculation.word(Start::Idle));
        self.words.store_conf(calculation.word(Start::Start));
    }

    /// What a check found, once its calculation ended.
    pub fn verdict(&self) -> VerificationResult {
        self.words.read_conf().verification_result()
    }

    /// Write `number` into `memory`'s first words.
    pub fn load(&mut self, memory: Memory, number: &Number) {
        for (index, word) in Index::every().into_iter().zip(number) {
            self.store(memory, index, *word);
        }
    }

    /// Read the number in `memory`'s first words into `number`: a secret
    /// leaves the block for its reader's place alone.
    pub fn read(&self, memory: Memory, number: &mut Number) {
        for (index, word) in Index::every().into_iter().zip(number) {
            *word = self.word(memory, index);
        }
    }

    /// Write zero into every word of every memory.
    ///
    /// SOURCE: `ESP_IDF_4D80C1B2_S31_ECC_LL`, `clear_param_registers`: the
    /// twelve words of each, whatever the curve.
    pub fn erase(&mut self) {
        for memory in Memory::ALL {
            for index in Index::every() {
                self.store(memory, index, 0);
            }
        }
    }

    fn store(&mut self, memory: Memory, index: Index<{ registers::k::COUNT }>, value: u32) {
        match memory {
            Memory::K => self.words.modify_k(index, |word| {
                word.set_data(value);
            }),
            Memory::Px => self.words.modify_px(index, |word| {
                word.set_data(value);
            }),
            Memory::Py => self.words.modify_py(index, |word| {
                word.set_data(value);
            }),
            Memory::Qx => self.words.modify_qx(index, |word| {
                word.set_data(value);
            }),
            Memory::Qy => self.words.modify_qy(index, |word| {
                word.set_data(value);
            }),
            Memory::Qz => self.words.modify_qz(index, |word| {
                word.set_data(value);
            }),
        }
    }

    fn word(&self, memory: Memory, index: Index<{ registers::k::COUNT }>) -> u32 {
        match memory {
            Memory::K => self.words.read_k(index).data(),
            Memory::Px => self.words.read_px(index).data(),
            Memory::Py => self.words.read_py(index).data(),
            Memory::Qx => self.words.read_qx(index).data(),
            Memory::Qy => self.words.read_qy(index).data(),
            Memory::Qz => self.words.read_qz(index).data(),
        }
    }
}
