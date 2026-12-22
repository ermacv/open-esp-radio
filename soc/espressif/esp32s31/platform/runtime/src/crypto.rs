//! The product AES engine: the one hardware AES owner, which the Wi-Fi
//! station, the library's user or boot-smoke's hart-1 task makes in its own place
//! and lends to each synchronous operation. Each block waits synchronously on the
//! accelerator's `STATE` flag.
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{AesPolled, AesRegisters};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::AesClock;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;

/// The accelerator as a synchronous AES-128 engine, its block settles
/// counted on the adopted CPU rate's counter.
pub type AesEngine<'a> =
    oer_soc_espressif_esp32s31_drivers_aes::AesBlocks<AesRegisters<'a>, CycleCounter>;

/// What the engine's last stop observed, its driver's record
/// ([`AesEngine`]'s `last_stop`).
pub use oer_soc_espressif_esp32s31_drivers_aes::AesStop;

/// AES as its one engine, on the clock that the owner of the crypto clocks
/// lends. The engine is made and lives in that owner's task.
pub const fn aes_engine<'a>(
    accelerator: &'a mut AesPolled,
    clock: AesClock<'a>,
    counter: CycleCounter,
) -> AesEngine<'a> {
    oer_soc_espressif_esp32s31_drivers_aes::AesBlocks::new(accelerator.on(clock), counter)
}
