//! The group's main watchdog (MWDT): one device over the
//! [`Watchdog`] division, with one atom, the stop.
//!
//! The hardware drops a store to the watchdog's words while its
//! write-protect word holds anything but the key, and applies its
//! configuration words only when the configuration latch is written. The
//! stop stores the key before its write and, after it, the latch and then
//! the lock: one sequence, so no write is lost to a locked watchdog and no
//! path leaves it unlocked or unlatched.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_wdt/esp32s31/include/hal/mwdt_ll.h:70-77,
//! 233,243` (`mwdt_ll_disable` clears `WDT_EN` alone; the key unlocks and
//! zero locks) and `components/bootloader_support/src/bootloader_init.c:106-110`
//! (flash boot protection cleared field by field); esp-hal 1f646c5
//! `esp-hal/src/timer/timg.rs:655-669` (the S31 latches its configuration,
//! a disable included); the unit's `ESP_IDF_4D59230D_S31_TIMG_WDT`.

use oer_portable_machine_mmio::{Placement, Shut};

use crate::registers::{Watchdog, clocks, wdtwprotect::WdtWkey};

#[cfg(test)]
mod tests;

/// The main watchdog's words behind the gate of its group's bus clock.
pub type ShutWatchdog<P> = Shut<Watchdog<P>, clocks::Bus>;

/// The group's main watchdog. The ROM may leave it running with flash boot
/// protection; its owner stops it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct MainWatchdog<P: Placement> {
    words: Watchdog<P>,
}

impl<P: Placement> MainWatchdog<P> {
    /// The device over its division.
    pub const fn new(words: Watchdog<P>) -> Self {
        Self { words }
    }

    /// Stop the watchdog: the key, then the enable and the flash boot
    /// protection cleared in one store (the stage actions and reset lengths
    /// kept), the latch, then the lock.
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
