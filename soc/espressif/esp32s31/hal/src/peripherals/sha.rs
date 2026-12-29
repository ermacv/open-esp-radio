//! SHA as the root gives it: the unit's accelerator (`ip/espressif/sha`), whose driver
//! sequences it, its interrupt's part, which a polling owner leaves unbound, and what it runs on
//! here, its view of the crypto clocks ([`ShaSupply`]). The owner polls: it enables no
//! SHA IRQ and no transfer by DMA.

use super::crypto_clocks::{CryptoClocksPlacement, ShaClock};
use oer_ip_espressif_sha_block::registers::{Interrupt, clocks};
use oer_portable_machine_mmio::{At, InterruptSource, StandsOn};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::ShaLine;
use oer_soc_espressif_esp32s31_pac::{instances, ownership::ShaPeripherals};

/// The accelerator, its state and its words.
pub use oer_ip_espressif_sha_block::{
    Accelerator, BlockWords, ShutEngine, State, StateWords, Supplied, Supply,
};

/// Where the accelerator lies.
pub type ShaPlacement = At<instances::Sha>;

/// SHA, split once from Root. The image's composition places it: the boot
/// hart keeps it in `Hardware`, or the image moves it to a secondary hart
/// through that hart's launch parts. Its gate and its reset are the crypto clocks'
/// (`Hardware::crypto_clocks`), whose owner goes with it and lends them there.
pub struct ShaParts {
    /// Shut: its gate is the crypto clocks' to open.
    accelerator: ShutEngine<ShaPlacement>,
    interrupt: ShaInterrupt,
}

impl ShaParts {
    pub(crate) fn new(sha: ShaPeripherals) -> Self {
        Self {
            accelerator: sha.sha_engine,
            interrupt: ShaInterrupt {
                _part: sha.sha_interrupt,
            },
        }
    }

    /// The accelerator for an owner that polls it: its interrupt stays unbound, and an
    /// interrupt nobody binds reaches no line.
    pub fn into_polled(self) -> ShaPolled {
        ShaPolled {
            accelerator: self.accelerator,
            _interrupt: self.interrupt,
        }
    }
}

/// The accelerator that is polled,
/// before the crypto clocks are lent to it. It may go to the task that owns
/// them.
pub struct ShaPolled {
    /// Shut: its gate is the crypto clocks' to open.
    accelerator: ShutEngine<ShaPlacement>,
    _interrupt: ShaInterrupt,
}

impl ShaPolled {
    /// The accelerator's registers, lent to the driver that polls it.
    pub const fn accelerator(&mut self) -> &mut ShutEngine<ShaPlacement> {
        &mut self.accelerator
    }
}

/// The SHA interrupt, the end of a transfer by DMA (TRM_S31_V02_SHA): the
/// polling owner keeps it unbound.
pub struct ShaInterrupt {
    _part: Interrupt<ShaPlacement>,
}

impl InterruptSource for ShaInterrupt {
    const SOURCE: oer_portable_machine_mmio::SourceNumber =
        <Interrupt<ShaPlacement> as InterruptSource>::SOURCE;
}

/// What the accelerator runs on here: its view of the crypto clocks, lent.
pub struct ShaSupply<'h>(ShaClock<'h>);

impl<'h> ShaSupply<'h> {
    /// Over its view. Nothing is written.
    pub const fn new(clock: ShaClock<'h>) -> Self {
        Self(clock)
    }
}

impl<'h> Supply for ShaSupply<'h> {
    type Place = ShaPlacement;
    type Reset = ShaLine<'h, CryptoClocksPlacement>;
    type Clocked = ShaClocked;
    type On<'a>
        = ShaOn<'a, 'h>
    where
        Self: 'a;

    fn on(&mut self) -> ShaOn<'_, 'h> {
        self.0.run_from_reset();
        ShaOn {
            clock: &self.0,
            clocked: ShaClocked(()),
        }
    }
}

/// The proof that SHA's gate is open: only [`ShaOn`] has one.
///
/// ```compile_fail,E0423
/// let _forged = oer_soc_espressif_esp32s31_hal::peripherals::sha::ShaClocked(());
/// ```
pub struct ShaClocked(());

/// [`ShaOn`] opens the gate of this instance.
impl StandsOn<clocks::Block, ShaClocked> for ShaPlacement {}

/// The accelerator with its gate open. Its end closes it.
#[must_use = "the gate closes with its guard"]
pub struct ShaOn<'a, 'h> {
    clock: &'a ShaClock<'h>,
    clocked: ShaClocked,
}

impl<'h> Supplied for ShaOn<'_, 'h> {
    type Reset = ShaLine<'h, CryptoClocksPlacement>;
    type Clocked = ShaClocked;

    fn reset_line(&self) -> &Self::Reset {
        self.clock.reset_line()
    }

    fn clocked(&self) -> &ShaClocked {
        &self.clocked
    }
}

impl Drop for ShaOn<'_, '_> {
    fn drop(&mut self) {
        self.clock.close();
    }
}
