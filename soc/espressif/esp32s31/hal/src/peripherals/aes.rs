//! CPU Typical AES atoms. Sequencing, completion waits and error policy are
//! the chip crypto driver's responsibility. The owner polls: it enables no
//! AES IRQ and no transfer by DMA.
//! The atoms are the unit's (`ip/espressif/aes`), with its sources; its gate
//! and its reset are the crypto clocks'.

use super::crypto_clocks::AesClock;
use oer_ip_espressif_aes_block::{Accelerator, registers::Interrupt};
use oer_portable_machine_mmio::{At, InterruptSource};
use oer_soc_espressif_esp32s31_pac::{instances, ownership::AesPeripherals};
use oer_soc_espressif_family_platform_interrupt_table::Silent;

/// The accelerator's named states and its words; a state without a name is
/// none the driver accepts.
pub use oer_ip_espressif_aes_block::{BlockWords, KeyWords, State};
/// The `STATE` field as read: a code of [`State`] or an unnamed one.
pub type AesStateField = oer_portable_values_bounded::bits::U32<2>;

/// Where the accelerator lies.
type AesPlacement = At<instances::Aes>;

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
/// (`Hardware::crypto_clocks`), whose owner goes with it and lends them there.
pub struct AesParts {
    accelerator: Accelerator<AesPlacement>,
    interrupt: AesInterrupt,
}

impl AesParts {
    pub(crate) fn new(aes: AesPeripherals) -> Self {
        Self {
            accelerator: Accelerator::new(aes.aes_engine),
            interrupt: AesInterrupt {
                _part: aes.aes_interrupt,
            },
        }
    }

    /// The accelerator for an owner that polls it: its interrupt is proven
    /// silent and stays unbound.
    pub fn into_polled(self, silent: Silent<AesInterrupt>) -> AesPolled {
        AesPolled {
            accelerator: self.accelerator,
            _interrupt: self.interrupt,
            _silent: silent,
        }
    }
}

/// The accelerator with the proof that no CPU line receives its interrupt,
/// before the crypto clocks are lent to it. It may go to the task that owns
/// them.
pub struct AesPolled {
    accelerator: Accelerator<AesPlacement>,
    _interrupt: AesInterrupt,
    _silent: Silent<AesInterrupt>,
}

impl AesPolled {
    /// The accelerator on its clock.
    pub const fn on<'a>(&'a mut self, clock: AesClock<'a>) -> AesRegisters<'a> {
        AesRegisters {
            accelerator: &mut self.accelerator,
            clock,
        }
    }
}

/// The AES interrupt, the end of a transfer by DMA (TRM_S31_V01_AES): the
/// polling owner keeps it unbound, and a composition proves by it that the
/// source is silent.
pub struct AesInterrupt {
    _part: Interrupt<AesPlacement>,
}

impl InterruptSource for AesInterrupt {
    const SOURCE: oer_portable_machine_mmio::SourceNumber =
        <Interrupt<AesPlacement> as InterruptSource>::SOURCE;
}

/// The accelerator on its clock, in the context that lends both.
pub struct AesRegisters<'a> {
    accelerator: &'a mut Accelerator<AesPlacement>,
    clock: AesClock<'a>,
}

impl Registers for AesRegisters<'_> {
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
        self.accelerator.disable_interrupt();
    }
    fn disable_dma(&mut self) {
        self.accelerator.disable_dma();
    }
    fn decrypt128(&mut self) {
        self.accelerator.decrypt128();
    }
    fn encrypt128(&mut self) {
        self.accelerator.encrypt128();
    }
    fn disable_pseudo_rounds(&mut self) {
        self.accelerator.disable_pseudo_rounds();
    }
    fn hold(&mut self) {
        self.accelerator.hold();
    }
    fn write_key(&mut self, words: &KeyWords) {
        self.accelerator.write_key(words);
    }
    fn write_block(&mut self, words: &BlockWords) {
        self.accelerator.write_block(words);
    }
    fn start(&mut self) {
        self.accelerator.start();
    }
    fn state(&self) -> AesStateField {
        self.accelerator.state()
    }
    fn read_block(&self) -> BlockWords {
        self.accelerator.read_block()
    }
}

#[cfg(test)]
mod tests {
    /// The image's composition places AES on a hart: the parts move by value
    /// through a secondary hart's launch mailbox, and the polled accelerator
    /// with its silence proof into that hart's task.
    #[test]
    fn aes_owners_move_to_the_hart_the_composition_places_them_on() {
        fn movable<T: Send>() {}
        movable::<super::AesParts>();
        movable::<super::AesPolled>();
        movable::<super::AesInterrupt>();
    }
}
