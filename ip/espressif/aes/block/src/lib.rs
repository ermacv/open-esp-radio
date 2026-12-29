#![no_std]
#![forbid(unsafe_code)]

//! Espressif's AES accelerator in its Typical mode: the CPU loads a key and
//! one block, starts the calculation and reads the block back. The unit names
//! no chip: a chip's register model makes the instance a type and binds what
//! [`registers::Outputs`] asks of it.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`): each
//!   register's fields and each division's type with its accessors.
//! - [`Accelerator`] has the atoms of a calculation. Their order, the wait
//!   for its end and what to do when it does not come are a driver's
//!   (`../driver/`), which switches it on and off by what its chip gives ([`Supply`]).
//! - The interrupt's clear, [`registers::Interrupt`], is the owner's and its
//!   handler's, reached through `&self`; its enable is the engine's. The
//!   Typical mode raises none.
//!
//! The interrupt's part cannot start a calculation, and the driver's cannot
//! acknowledge without the interrupt's:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_aes_block::registers::Interrupt;
//! # use oer_portable_machine_mmio::Host;
//! fn start(interrupt: &Interrupt<Host<'_>>) {
//!     interrupt.trigger_trigger_trigger();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_aes_block::registers::Engine;
//! # use oer_portable_machine_mmio::Host;
//! fn clear(mut engine: Engine<Host<'_>>) {
//!     engine.trigger_int_clear_int_clear();
//! }
//! ```

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{Placement, ResetBy, ResetLine, Shut, StandsOn};
use oer_portable_values_bounded::{Index, bits::U32};

pub use registers::state::State;
use registers::{
    Engine, clocks,
    dma_enable::DmaEnable,
    free::Free,
    int_ena::IntEna,
    mode::{Mode, UseHardwareKey},
    pseudo::PseudoEn,
    resets,
};

/// The registers and the divisions, rendered from the unit's facts.
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;

/// A block of 128 bits, its first four octets in the first word, the least
/// significant first (`TRM_S31_V01_AES`).
pub type BlockWords = [u32; registers::text_in::COUNT];
/// The key's words, in the same order.
pub type KeyWords = [u32; registers::key::COUNT];

const _: () = if registers::text_out::COUNT != registers::text_in::COUNT {
    panic!("a block comes out as it goes in");
};

/// What an instance runs on, which its chip gives: its gate and its reset lie in a word of another
/// block. The driver takes it and switches the accelerator on by it for as long as it needs it.
pub trait Supply {
    /// Where the instance lies.
    type Place: Placement
        + ResetBy<resets::Block, Self::Reset>
        + StandsOn<clocks::Block, Self::Clocked>;
    /// The line that holds it in its reset.
    type Reset: ResetLine<resets::Block>;
    /// What shows that its gate is open. The guard alone lends it.
    type Clocked;
    /// The instance with its gate open. The guard's end closes it.
    type On<'a>: Supplied<Reset = Self::Reset, Clocked = Self::Clocked>
    where
        Self: 'a;

    /// Its gate opened, then its reset set and released.
    fn on(&mut self) -> Self::On<'_>;
}

/// The guard of a [`Supply`] that is on.
pub trait Supplied {
    type Reset;
    type Clocked;

    /// The line that holds the instance in its reset.
    fn reset_line(&self) -> &Self::Reset;

    /// The proof that opens the instance's registers (`oer_portable_machine_mmio::Shut::opened`).
    fn clocked(&self) -> &Self::Clocked;
}

/// The driver's registers, as the chip's root gives them out: without the proof of the clock they are none.
pub type ShutEngine<P> = Shut<Engine<P>, clocks::Block>;

/// The driver's part of the accelerator.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Accelerator<P: Placement> {
    words: Engine<P>,
}

impl<P: Placement> Accelerator<P> {
    pub const fn new(words: Engine<P>) -> Self {
        Self { words }
    }

    /// Let nothing raise the interrupt.
    pub fn disable_interrupt(&mut self) {
        self.words.modify_int_ena(|word| {
            word.set_int_ena(IntEna::Disabled);
        });
    }

    /// Select the Typical mode: no block comes by DMA.
    pub fn disable_dma(&mut self) {
        self.words.modify_dma_enable(|word| {
            word.set_dma_enable(DmaEnable::Typical);
        });
    }

    /// Decrypt from here on, by a key of 128 bits the CPU gives.
    pub fn decrypt128(&mut self) {
        self.words.modify_mode(|word| {
            word.set_mode(Mode::Decrypt128);
            word.set_use_hardware_key(UseHardwareKey::Software);
        });
    }

    /// Encrypt from here on, by a key of 128 bits the CPU gives.
    pub fn encrypt128(&mut self) {
        self.words.modify_mode(|word| {
            word.set_mode(Mode::Encrypt128);
            word.set_use_hardware_key(UseHardwareKey::Software);
        });
    }

    /// Do no pseudo-round beside the real ones.
    pub fn disable_pseudo_rounds(&mut self) {
        self.words.modify_pseudo(|word| {
            word.set_pseudo_en(PseudoEn::Disabled);
        });
    }

    /// Hold the accelerator: the RSA_DS block takes it from no calculation.
    ///
    /// SOURCE: `TRM_S31_V01_AES`: `FREE` = 0 prevents it.
    pub fn hold(&mut self) {
        self.words.modify_free(|word| {
            word.set_free(Free::Held);
        });
    }

    /// Write the key's eight words. A key of 128 bits is the first four.
    pub fn write_key(&mut self, words: &KeyWords) {
        for (index, value) in Index::every().zip(words) {
            self.words.modify_key(index, |word| {
                word.set_data(*value);
            });
        }
    }

    /// Write the block to calculate over.
    pub fn write_block(&mut self, words: &BlockWords) {
        for (index, value) in Index::every().zip(words) {
            self.words.modify_text_in(index, |word| {
                word.set_data(*value);
            });
        }
    }

    /// Start the calculation over the block.
    pub fn start(&mut self) {
        self.words.trigger_trigger_trigger();
    }

    /// The state as the hardware shows it: a code of [`State`] or one with no
    /// name.
    pub fn state(&self) -> U32<2> {
        self.words.read_state().state()
    }

    /// The calculated block, once the state is [`State::Idle`] again.
    pub fn read_block(&self) -> BlockWords {
        Index::array().map(|index| self.words.read_text_out(index).data())
    }
}
