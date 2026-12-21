//! Each timer group's main watchdog (MWDT): one device a group, over the
//! PAC's `Timg0Wdt` and `Timg1Wdt` parts, with one atom, the stop.
//!
//! The hardware drops a store to the watchdog's words while its
//! write-protect word holds anything but the key, and applies its
//! configuration words only when the configuration latch is written. The
//! stop stores the key before its write and, after it, the latch and then
//! the lock: one sequence, so no write is lost to a locked watchdog and no
//! path leaves it unlocked or unlatched.
//!
//! The two groups' parts are two types of the PAC with the same words, each
//! with its own accessors and no type or trait that names both, so one macro
//! defines both devices.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_wdt/esp32s31/include/hal/mwdt_ll.h:70-77,
//! 233,243` (`mwdt_ll_disable` clears `WDT_EN` alone; the key unlocks and
//! zero locks) and `components/bootloader_support/src/bootloader_init.c:106-110`
//! (flash boot protection cleared field by field); esp-hal 1f646c5
//! `esp-hal/src/timer/timg.rs:655-669` (the S31 latches its configuration,
//! a disable included); the model's `ESP_IDF_4D59230D_S31_TIMG_WDT`.

use oer_chips_esp32s31_pac::{
    instances,
    timg::{Timg0Wdt, Timg1Wdt, wdtwprotect::WdtWkey},
};
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;

/// One timer group's main watchdog over its PAC part.
macro_rules! main_watchdog {
    ($(#[$doc:meta])* $device:ident, $part:ident, $instance:ident) => {
        $(#[$doc])*
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct $device<P: Placement = Fixed<{ instances::$instance::BASE }>> {
            words: $part<P>,
        }

        impl<P: Placement> $device<P> {
            /// The device over its part.
            pub const fn new(words: $part<P>) -> Self {
                Self { words }
            }

            /// Stop the watchdog: the key, then the enable and the flash
            /// boot protection cleared in one store (the stage actions and
            /// reset lengths kept), the latch, then the lock.
            pub fn stop(&mut self) {
                self.words.modify_wdtwprotect(|w| {
                    w.set_wdt_wkey(WdtWkey::Unlock);
                });
                self.words.modify_wdtconfig0(|w| {
                    w.clear_wdt_en().clear_wdt_flashboot_mod_en();
                });
                self.words.trigger_wdtconfig0_wdt_conf_update_en();
                self.words.modify_wdtwprotect(|w| {
                    w.set_wdt_wkey(WdtWkey::Lock);
                });
            }
        }
    };
}

main_watchdog!(
    /// Timer group zero's main watchdog. The ROM arms it with flash boot
    /// protection; its owner stops it.
    MainWatchdog0,
    Timg0Wdt,
    timg0
);

main_watchdog!(
    /// Timer group one's main watchdog, which its owner stops once the
    /// group runs.
    MainWatchdog1,
    Timg1Wdt,
    timg1
);
