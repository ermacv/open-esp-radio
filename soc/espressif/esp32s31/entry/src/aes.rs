//! The S31 AES accelerator as the image's one synchronous AES-128 engine.

use oer_soc_espressif_esp32s31_hal::peripherals::aes::AesInterrupt;
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::CryptoSource;

use super::{AesPeripheral, Boot, Error};

/// The accelerator as a synchronous AES-128 engine
/// (`oer_portable_crypto::block::Aes128Engine`): each block waits on its `STATE`
/// flag within its settle, and the AES interrupt stays silent. An operation
/// borrows it for the length of its call (`oer_portable_crypto::rfc3394::unwrap`),
/// so it is free again on return.
pub type AesEngine = oer_soc_espressif_esp32s31_platform_runtime::crypto::AesEngine;

/// What the engine's last stop observed: its record, which the engine's
/// holder reads (`AesEngine::last_stop`); the engine's callers see only that
/// it stopped.
pub use oer_soc_espressif_esp32s31_platform_runtime::crypto::AesStop;

impl AesPeripheral {
    /// The accelerator as the image's AES engine, owned by the caller from
    /// here. It runs from the 240 MHz reference.
    ///
    /// # Errors
    /// [`Error::InterruptRouted`] when the table routes the AES interrupt.
    pub fn engine(self, boot: &mut Boot) -> Result<AesEngine, Error> {
        let silent = boot
            .router()
            .silent::<AesInterrupt>()
            .map_err(|_| Error::InterruptRouted)?;
        Ok(
            oer_soc_espressif_esp32s31_platform_runtime::crypto::aes_engine(
                self.parts,
                self.clocks,
                CryptoSource::Reference240(self.reference_240),
                silent,
                boot.cycles,
            ),
        )
    }
}
