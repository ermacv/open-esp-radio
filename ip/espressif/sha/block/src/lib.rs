#![no_std]
#![forbid(unsafe_code)]

//! Espressif's SHA accelerator in its Typical mode: the CPU loads one block of
//! a message and the state behind the blocks before it, starts the calculation
//! and reads the state back. The unit names no chip: a chip's register model
//! makes the instance a type and binds what [`registers::Outputs`] asks of it.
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
//! Nothing of a message stays in the accelerator between two blocks that its
//! asker does not read out: another message may be hashed between them.
//!
//! The interrupt's part cannot start a calculation:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_sha_block::registers::Interrupt;
//! # use oer_portable_machine_mmio::Host;
//! fn start(interrupt: &Interrupt<Host<'_>>) {
//!     interrupt.trigger_start_start();
//! }
//! ```

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{Placement, ResetBy, ResetLine, Shut, StandsOn};
use oer_portable_values_bounded::Index;

use registers::{Engine, clocks, free::Free, int_ena::IntEna, mode::Mode, resets};

/// Whether it calculates.
pub use registers::busy::State;

/// The registers and the divisions, rendered from the unit's facts.
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;

/// A block of 512 bits, its first four octets in the first word, the first of
/// them the least significant (`ESP_IDF_4D80C1B2_S31_SHA_REG_H`).
pub type BlockWords = [u32; 16];
/// The state of a hash of blocks of 512 bits, in the same order: its octets are
/// the digest's behind the last block. SHA-1 has the first five words and reads no other
/// (`HW726_S31_SHA_ROUNDS_20261228`).
pub type StateWords = [u32; 8];

const _: () = if registers::m::COUNT < 16 || registers::h::COUNT < 8 {
    panic!("the memories hold a block and a state");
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

    /// Hold the accelerator: the RSA_DS and the HMAC block take it from no
    /// calculation.
    ///
    /// SOURCE: `TRM_S31_V02_SHA`: `FREE` = 0 prevents it.
    pub fn hold(&mut self) {
        self.words.modify_free(|word| {
            word.set_free(Free::Held);
        });
    }

    /// Hash by SHA-1 from here on.
    pub fn sha1(&mut self) {
        self.words.modify_mode(|word| {
            word.set_mode(Mode::Sha1);
        });
    }

    /// Hash by SHA-256 from here on.
    pub fn sha256(&mut self) {
        self.words.modify_mode(|word| {
            word.set_mode(Mode::Sha256);
        });
    }

    /// Write the first `N` words of the block to hash; the others stay as they lie, behind a
    /// calculation too (`HW726_S31_SHA_ROUNDS_20261228`). It may be
    /// written while the one before it is hashed (`TRM_S31_V02_SHA`).
    pub fn write_block<const N: usize>(&mut self, words: &[u32; N]) {
        const {
            if N > 16 {
                panic!("a block has sixteen words");
            }
        }
        for (index, value) in Index::every().zip(words) {
            self.words
                .store_m(index, registers::m::Whole { data: *value });
        }
    }

    /// Write the first `N` words of the state that [`Self::resume`] goes on from.
    pub fn write_state<const N: usize>(&mut self, words: &[u32; N]) {
        const {
            if N > 8 {
                panic!("a state has eight words");
            }
        }
        for (index, value) in Index::every().zip(words) {
            self.words
                .store_h(index, registers::h::Whole { data: *value });
        }
    }

    /// Hash the block from the initial state of its hash, which the
    /// accelerator has.
    pub fn start(&mut self) {
        self.words.trigger_start_start();
    }

    /// Hash the block from the state that is written.
    pub fn resume(&mut self) {
        self.words.trigger_continue_continue();
    }

    /// Whether it still calculates.
    pub fn state(&self) -> State {
        self.words.read_busy().state()
    }

    /// The first `N` words of the state behind the block into `state`, once [`Self::state`] is
    /// [`State::Idle`]. A state may be a secret: it lies in its owner's place alone.
    pub fn read_state<const N: usize>(&self, state: &mut [u32; N]) {
        const {
            if N > 8 {
                panic!("a state has eight words");
            }
        }
        for (value, index) in state.iter_mut().zip(Index::every()) {
            *value = self.words.read_h(index).data();
        }
    }

    /// The block's words as they lie.
    pub fn read_block(&self) -> BlockWords {
        let mut block = BlockWords::default();
        for (value, index) in block.iter_mut().zip(Index::every()) {
            *value = self.words.read_m(index).data();
        }
        block
    }
}
