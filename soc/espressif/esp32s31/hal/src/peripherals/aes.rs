//! AES as the root gives it: the unit's accelerator (`ip/espressif/aes`), whose driver
//! sequences it, its interrupt's part, which a polling owner leaves unbound, and what it runs on
//! here, its view of the crypto clocks ([`AesSupply`]). The owner polls: it enables no
//! AES IRQ and no transfer by DMA.

use super::crypto_clocks::{AesClock, CryptoClocksPlacement};
use oer_ip_espressif_aes_block::registers::{Interrupt, clocks};
use oer_portable_machine_mmio::{At, InterruptSource, StandsOn};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::AesLine;
use oer_soc_espressif_esp32s31_pac::{instances, ownership::AesPeripherals};

/// The accelerator, its named states and its words; a state without a name is
/// none the driver accepts.
pub use oer_ip_espressif_aes_block::{
    Accelerator, BlockWords, KeyWords, ShutEngine, State, Supplied, Supply,
};

/// Where the accelerator lies.
pub type AesPlacement = At<instances::Aes>;

/// AES, split once from Root. The image's composition places it: the boot
/// hart keeps it in `Hardware`, or the image moves it to a secondary hart
/// through that hart's launch parts. Its gate and its reset are the crypto clocks'
/// (`Hardware::crypto_clocks`), whose owner goes with it and lends them there.
pub struct AesParts {
    /// Shut: its gate is the crypto clocks' to open.
    accelerator: ShutEngine<AesPlacement>,
    interrupt: AesInterrupt,
}

impl AesParts {
    pub(crate) fn new(aes: AesPeripherals) -> Self {
        Self {
            accelerator: aes.aes_engine,
            interrupt: AesInterrupt {
                _part: aes.aes_interrupt,
            },
        }
    }

    /// The accelerator for an owner that polls it: its interrupt stays unbound, and an
    /// interrupt nobody binds reaches no line.
    pub fn into_polled(self) -> AesPolled {
        AesPolled {
            accelerator: self.accelerator,
            _interrupt: self.interrupt,
        }
    }
}

/// The accelerator that is polled,
/// before the crypto clocks are lent to it. It may go to the task that owns
/// them.
pub struct AesPolled {
    /// Shut: its gate is the crypto clocks' to open.
    accelerator: ShutEngine<AesPlacement>,
    _interrupt: AesInterrupt,
}

impl AesPolled {
    /// The accelerator's registers, lent to the driver that polls it.
    pub const fn accelerator(&mut self) -> &mut ShutEngine<AesPlacement> {
        &mut self.accelerator
    }
}

/// The AES interrupt, the end of a transfer by DMA (TRM_S31_V01_AES): the
/// polling owner keeps it unbound.
pub struct AesInterrupt {
    _part: Interrupt<AesPlacement>,
}

impl InterruptSource for AesInterrupt {
    const SOURCE: oer_portable_machine_mmio::SourceNumber =
        <Interrupt<AesPlacement> as InterruptSource>::SOURCE;
}

/// What the accelerator runs on here: its view of the crypto clocks, lent.
pub struct AesSupply<'h>(AesClock<'h>);

impl<'h> AesSupply<'h> {
    /// Over its view. Nothing is written.
    pub const fn new(clock: AesClock<'h>) -> Self {
        Self(clock)
    }
}

impl<'h> Supply for AesSupply<'h> {
    type Place = AesPlacement;
    type Reset = AesLine<'h, CryptoClocksPlacement>;
    type Clocked = AesClocked;
    type On<'a>
        = AesOn<'a, 'h>
    where
        Self: 'a;

    fn on(&mut self) -> AesOn<'_, 'h> {
        self.0.run_from_reset();
        AesOn {
            clock: &self.0,
            clocked: AesClocked(()),
        }
    }
}

/// The proof that AES's gate is open: only [`AesOn`] has one.
///
/// ```compile_fail,E0423
/// let _forged = oer_soc_espressif_esp32s31_hal::peripherals::aes::AesClocked(());
/// ```
pub struct AesClocked(());

/// [`AesOn`] opens the gate of this instance.
impl StandsOn<clocks::Block, AesClocked> for AesPlacement {}

/// The accelerator with its gate open. Its end closes it.
#[must_use = "the gate closes with its guard"]
pub struct AesOn<'a, 'h> {
    clock: &'a AesClock<'h>,
    clocked: AesClocked,
}

impl<'h> Supplied for AesOn<'_, 'h> {
    type Reset = AesLine<'h, CryptoClocksPlacement>;
    type Clocked = AesClocked;

    fn reset_line(&self) -> &Self::Reset {
        self.clock.reset_line()
    }

    fn clocked(&self) -> &AesClocked {
        &self.clocked
    }
}

impl Drop for AesOn<'_, '_> {
    fn drop(&mut self) {
        self.clock.close();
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
