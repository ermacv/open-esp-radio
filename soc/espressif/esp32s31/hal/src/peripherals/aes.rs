//! CPU Typical AES atoms. Sequencing, completion waits and error policy are
//! the chip crypto driver's responsibility. The owner polls: it enables no
//! AES IRQ and no transfer by DMA.
//! SOURCE: ESP_IDF_4D80C1B2_S31_AES and TRM_S31_V01_AES in registers/evidence.

use super::crypto_clocks::AesClock;
use oer_portable_mmio::InterruptSource;
use oer_soc_espressif_esp32s31_pac::{aes, ownership::AesPeripherals};
use oer_soc_espressif_family_platform_interrupt_table::Silent;

mod ops;
#[cfg(test)]
mod ops_tests;

/// The generated Typical/DMA status names; a code without one is no state
/// the driver accepts.
pub use oer_soc_espressif_esp32s31_pac::aes::state::State as AesState;
/// The `STATE` field as read: a code of [`AesState`] or an unnamed one.
pub type AesStateField = oer_portable_bounded::bits::U32<2>;

/// One CPU block, with geometry checked against the generated register model.
pub type BlockWords = [u32; aes::text_in::COUNT];
pub type KeyWords = [u32; aes::key::COUNT];

/// Hardware atoms used by the S31 driver and its fake register port.
pub trait Registers {
    /// The accelerator's gate open and the accelerator run from its reset.
    fn run_from_reset(&mut self);
    /// Its reset set and released, its gate open.
    fn reset(&mut self);
    /// Its gate closed.
    fn close_gate(&mut self);
    fn disable_interrupt(&mut self);
    fn disable_dma(&mut self);
    fn decrypt128(&mut self);
    fn encrypt128(&mut self);
    fn disable_pseudo_rounds(&mut self);
    fn hold(&mut self);
    fn write_key(&mut self, words: &KeyWords);
    fn write_block(&mut self, words: &BlockWords);
    fn start(&mut self);
    fn state(&self) -> AesStateField;
    fn read_block(&self) -> BlockWords;
}

/// AES, split once from Root. The image's composition places it: the boot
/// hart keeps it in `Hardware`, or the image moves it to a secondary hart
/// through that hart's launch parts, whose router then gives the polling engine
/// its `Silent` proof. Its gate and its reset are the crypto clocks'
/// (`Hardware::crypto_clocks`), which go with it.
pub struct AesParts {
    program: aes::AesProgram,
    interrupt: AesInterrupt,
}

impl AesParts {
    pub(crate) fn new(aes: AesPeripherals) -> Self {
        Self {
            program: aes.aes_program,
            interrupt: AesInterrupt {
                _part: aes.aes_interrupt,
            },
        }
    }

    /// Retain the unbound interrupt capability while polling Typical AES,
    /// with AES's part of the crypto clocks.
    pub fn into_polled(self, clock: AesClock, silent: Silent<AesInterrupt>) -> AesRegisters {
        AesRegisters {
            program: self.program,
            clock,
            interrupt: self.interrupt,
            silent,
        }
    }
}

/// The AES interrupt, the end of a transfer by DMA (TRM_S31_V01_AES): the
/// polling owner keeps it unbound, and a composition proves by it that the
/// source is silent.
pub struct AesInterrupt {
    _part: aes::AesInterrupt,
}

impl InterruptSource for AesInterrupt {
    const SOURCE: oer_portable_mmio::SourceNumber = <aes::AesInterrupt as InterruptSource>::SOURCE;
}

/// The sole program owner, retaining proof that no CPU line receives AES IRQ.
pub struct AesRegisters {
    program: aes::AesProgram,
    clock: AesClock,
    interrupt: AesInterrupt,
    silent: Silent<AesInterrupt>,
}

impl AesRegisters {
    /// The accelerator, its part of the crypto clocks and the proof of its
    /// silence, as [`AesParts::into_polled`] took them.
    pub fn into_parts(self) -> (AesParts, AesClock, Silent<AesInterrupt>) {
        (
            AesParts {
                program: self.program,
                interrupt: self.interrupt,
            },
            self.clock,
            self.silent,
        )
    }
}

impl Registers for AesRegisters {
    fn run_from_reset(&mut self) {
        self.clock.run_from_reset();
    }
    fn reset(&mut self) {
        self.clock.reset();
    }
    fn close_gate(&mut self) {
        self.clock.close();
    }
    fn disable_interrupt(&mut self) {
        ops::disable_interrupt(&mut self.program);
    }
    fn disable_dma(&mut self) {
        ops::disable_dma(&mut self.program);
    }
    fn decrypt128(&mut self) {
        ops::decrypt128(&mut self.program);
    }
    fn encrypt128(&mut self) {
        ops::encrypt128(&mut self.program);
    }
    fn disable_pseudo_rounds(&mut self) {
        ops::disable_pseudo_rounds(&mut self.program);
    }
    fn hold(&mut self) {
        ops::hold(&mut self.program);
    }
    fn write_key(&mut self, words: &KeyWords) {
        ops::write_key(&mut self.program, words);
    }
    fn write_block(&mut self, words: &BlockWords) {
        ops::write_block(&mut self.program, words);
    }
    fn start(&mut self) {
        ops::start(&mut self.program);
    }
    fn state(&self) -> AesStateField {
        ops::state(&self.program)
    }
    fn read_block(&self) -> BlockWords {
        ops::read_block(&self.program)
    }
}

#[cfg(test)]
mod tests {
    /// The image's composition places AES on a hart: the parts move by value
    /// through a secondary hart's launch mailbox, and the polled owner and
    /// its silence proof into that hart's task.
    #[test]
    fn aes_owners_move_to_the_hart_the_composition_places_them_on() {
        fn movable<T: Send>() {}
        movable::<super::AesParts>();
        movable::<super::AesRegisters>();
        movable::<super::AesInterrupt>();
    }
}
