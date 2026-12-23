//! The S31 AES accelerator as the image's one synchronous AES-128 engine.

use oer_soc_espressif_esp32s31_hal::peripherals::aes::{AesInterrupt, AesPolled};
pub use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{
    AesClock, CryptoClocksOn, CryptoSource, CryptoViews,
};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;

use super::{AesPeripheral, Boot, CryptoPeripheral, Error};

/// The accelerator as a synchronous AES-128 engine
/// (`oer_portable_crypto_contracts_engine::block::Aes128Engine`): each block waits on its `STATE`
/// flag within its settle, and the AES interrupt stays silent. An operation
/// borrows it for the length of its call (`oer_portable_crypto_contracts_engine::rfc3394::unwrap`),
/// so it is free again on return.
pub type AesEngine<'a> = oer_soc_espressif_esp32s31_composition::crypto::AesEngine<'a>;

/// What the engine's last stop observed: its record, which the engine's
/// holder reads (`AesEngine::last_stop`); the engine's callers see only that
/// it stopped.
pub use oer_soc_espressif_esp32s31_composition::crypto::AesStop;

impl AesPeripheral {
    /// The accelerator for an engine that polls it.
    ///
    /// # Errors
    /// [`Error::InterruptRouted`] when the table routes the AES interrupt.
    pub fn open(self, boot: &mut Boot) -> Result<AesAccelerator, Error> {
        let silent = boot
            .router()
            .silent::<AesInterrupt>()
            .map_err(|_| Error::InterruptRouted)?;
        Ok(AesAccelerator {
            accelerator: self.0.into_polled(silent),
            cycles: boot.cycles,
        })
    }
}

/// The AES accelerator, open. It goes to the task that owns the crypto
/// clocks, which makes the engine there.
pub struct AesAccelerator {
    accelerator: AesPolled,
    cycles: CycleCounter,
}

impl AesAccelerator {
    /// The image's AES engine, on the clock [`CryptoClocksOn::lend`] gives.
    pub const fn engine<'a>(&'a mut self, clock: AesClock<'a>) -> AesEngine<'a> {
        oer_soc_espressif_esp32s31_composition::crypto::aes_engine(
            &mut self.accelerator,
            clock,
            self.cycles,
        )
    }
}

impl CryptoPeripheral {
    /// The crypto blocks' clocks on, from the 240 MHz reference. No image
    /// asks for the crystal; one that keeps the reference's PLL off would.
    pub fn on(self) -> CryptoClocksOn {
        self.clocks
            .set_up(CryptoSource::Reference240(self.reference_240))
    }
}
