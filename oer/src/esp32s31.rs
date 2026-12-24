//! What the start of an image on the ESP32-S31 names: the one module of the image that
//! knows its chip (`start.rs`) takes everything from here.

/// The generator's words.
pub use oer_soc_espressif_esp32s31_composition::platform::Entropy;
/// How the last start ended and how many ended so in a row, and the program's own word
/// of this one: that it is well, that it ends by a fault, that the chip restarts.
pub use oer_soc_espressif_esp32s31_composition::start::{
    End, Last, Well, program_fault, restart_chip,
};
/// Where a hart stood when it was reset, which [`Last`] tells, and what locked it.
pub use oer_soc_espressif_esp32s31_composition::stood::{Exception, Lockup, Stood};
/// What `main` is given, and the steps of a start.
pub use oer_soc_espressif_esp32s31_composition::{
    entry,
    start::{Chip, Controller, First, Hart0, Nothing, StartFault, Time, Timer},
};
/// The interrupt table and its tokens.
pub use oer_soc_espressif_esp32s31_entry::{InterruptTable, Interrupts};
/// One of the futures the executor runs.
pub use oer_soc_espressif_family_platform_executor::Root;

/// The USB Serial/JTAG console.
#[cfg(feature = "console")]
pub mod console {
    pub use oer_soc_espressif_esp32s31_composition::console::{Console, Pads};
    pub use oer_soc_espressif_esp32s31_entry::console::open;
}

/// The AES accelerator as one synchronous AES-128 engine.
pub mod aes {
    pub use oer_soc_espressif_esp32s31_composition::crypto::{AesEngine, AesStop, aes_engine};
    pub use oer_soc_espressif_esp32s31_hal::peripherals::{
        aes::AesInterrupt, crypto_clocks::CryptoSource,
    };
}

/// The clock of what a network counts.
#[cfg(feature = "network")]
pub use oer_soc_espressif_esp32s31_entry::Cycles;
