//! SHA as the root gives it: the unit's accelerator (`ip/espressif/sha`), whose driver
//! sequences it, and its interrupt's part, which a polling owner leaves unbound. What it runs on
//! is its view of the crypto clocks (`ShaClock`). The owner polls: it enables no
//! SHA IRQ and no transfer by DMA.

use oer_ip_espressif_sha_block::registers::Interrupt;
use oer_portable_machine_mmio::{At, InterruptSource};
use oer_soc_espressif_esp32s31_pac::{instances, ownership::ShaPeripherals};

/// The accelerator, its state and its words.
pub use oer_ip_espressif_sha_block::{Accelerator, BlockWords, State, StateWords};

/// Where the accelerator lies.
pub type ShaPlacement = At<instances::Sha>;

/// SHA, split once from Root. The image's composition places it: the boot
/// hart keeps it in `Hardware`, or the image moves it to a secondary hart
/// through that hart's launch parts. Its gate and its reset are the crypto clocks'
/// (`Hardware::crypto_clocks`), whose owner goes with it and lends them there.
pub struct ShaParts {
    accelerator: Accelerator<ShaPlacement>,
    interrupt: ShaInterrupt,
}

impl ShaParts {
    pub(crate) fn new(sha: ShaPeripherals) -> Self {
        Self {
            accelerator: Accelerator::new(sha.sha_engine),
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
    accelerator: Accelerator<ShaPlacement>,
    _interrupt: ShaInterrupt,
}

impl ShaPolled {
    /// The accelerator, lent to the driver that polls it.
    pub const fn accelerator(&mut self) -> &mut Accelerator<ShaPlacement> {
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
