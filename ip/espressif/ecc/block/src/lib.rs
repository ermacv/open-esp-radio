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
//!   ECDSA block, the configuration, a memory's number, the start, what the
//!   hardware shows and the erasure. Their order, the
//!   wait and what to do when a calculation does not end are a driver's.
//! - The interrupt's part, [`registers::Interrupt`], is its handler's.
//!
//! The interrupt's part cannot start a calculation or read a memory, and the
//! driver's cannot acknowledge what the handler serves:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_ecc_block::registers::Interrupt;
//! # use oer_portable_mmio::Host;
//! fn start(mut interrupt: Interrupt<Host<'_>>) {
//!     interrupt.store_conf(todo!());
//! }
//! ```
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_ecc_block::registers::Engine;
//! # use oer_portable_mmio::Host;
//! fn clear(mut engine: Engine<Host<'_>>) {
//!     engine.trigger_int_clr_calc_done_int_clr();
//! }
//! ```

#[cfg(test)]
extern crate std;

use oer_portable_bounded::Index;
use oer_portable_mmio::Placement;

pub use registers::conf::{ModBase, SecurityMode, VerificationResult, WorkMode};
use registers::{
    Engine,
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

/// The driver's part of the accelerator.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Accelerator<P: Placement> {
    words: Engine<P>,
}

impl<P: Placement> Accelerator<P> {
    pub const fn new(words: Engine<P>) -> Self {
        Self { words }
    }

    /// Hold the accelerator: the ECDSA block takes it from no calculation.
    pub fn hold(&mut self) {
        self.words.modify_free(|word| {
            word.set_free(Free::Held);
        });
    }

    /// Let the end of a calculation raise the interrupt.
    pub fn enable_interrupt(&mut self) {
        self.words.modify_int_ena(|word| {
            word.set_calc_done_int_ena(CalcDoneIntEna::Enabled);
        });
    }

    /// Let nothing raise the interrupt.
    pub fn disable_interrupt(&mut self) {
        self.words.modify_int_ena(|word| {
            word.set_calc_done_int_ena(CalcDoneIntEna::Disabled);
        });
    }

    /// Select `calculation`, on P-256, with no start. Nothing runs
    /// meanwhile: the store would hide a running calculation, not end it.
    pub fn configure(&mut self, calculation: Calculation) {
        self.words.store_conf(calculation.word(Start::Idle));
    }

    /// Start `calculation`, which is configured.
    ///
    /// SOURCE: `ESP_IDF_4D80C1B2_S31_ECC_LL`, `ecc_ll_start_calc`: the
    /// configured word with its start, in a store of its own.
    pub fn start(&mut self, calculation: Calculation) {
        self.words.store_conf(calculation.word(Start::Start));
    }

    /// Whether the start is still set: the hardware clears it at the end of
    /// what [`Self::start`] started. It is no end after another store of the
    /// word.
    pub fn is_started(&self) -> bool {
        matches!(self.words.read_conf().start(), Start::Start)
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

    /// The number in `memory`'s first words.
    pub fn number(&self, memory: Memory) -> Number {
        let mut number = Number::default();
        for (index, word) in Index::every().into_iter().zip(&mut number) {
            *word = self.word(memory, index);
        }
        number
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
