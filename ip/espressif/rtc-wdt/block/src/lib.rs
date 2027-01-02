#![no_std]
#![forbid(unsafe_code)]

//! Espressif's RTC watchdog (RWDT), over the unit's division [`registers::Watchdog`],
//! and the super watchdog (SWD), over [`registers::SuperWatchdog`].
//!
//! Each has a write-protect word; the hardware drops a store to the
//! watchdog's other words while the word holds anything but the key. Every
//! atom stores the key before its writes and the lock after them: one
//! sequence, so no write is lost to a locked watchdog and no path leaves
//! it unlocked.
//!
//! The RTC watchdog is a device of two types: [`RtcWatchdog`], as found,
//! and [`ArmedRtcWatchdog`], which [`RtcWatchdog::arm`] gives and
//! [`ArmedRtcWatchdog::disarm`] takes back. The ROM and the loader hand it
//! over armed; arming it is its set-up, with no compare and no reset: its
//! hold is counted from a rate its owner measures, and nothing short of the
//! chip's reset resets it.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_wdt/esp32s31/include/hal/rwdt_ll.h:25-27,
//! 117-123,265-268,275-278` (the keys, the stage's hold and action, the
//! feed, the lock) and `components/bootloader_support/src/bootloader_init.c:76-104`
//! (`bootloader_config_wdt`: the loader arms the RTC watchdog before the
//! image runs); the model's `ESP_IDF_4D59230D_S31_RTC_WDT`.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;

use registers::{swd_wprotect::SwdWkey, wprotect::WdtWkey};

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

pub use registers::dictionaries::StageAction;
use registers::dictionaries::WatchdogPause;

#[cfg(test)]
mod tests;

/// A count of the RTC slow clock's ticks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlowTicks(u64);

impl SlowTicks {
    /// `count` ticks.
    pub const fn new(count: u64) -> Self {
        Self(count)
    }
}

/// Stage 0's hold: how long the RTC watchdog waits after a feed before
/// stage 0's action, as the word the hardware counts, the slow clock's
/// ticks halved. The hardware counts the word shifted back by one plus the
/// eFuse `WDT_DELAY_SEL` bit, so the action follows the ticks, or twice
/// them on a chip whose eFuse selects the longer delay.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rwdt_ll.h:117-123` (`config1 = timeout_ticks
/// >> (1 + EFUSE_WDT_DELAY_SEL)`) and `efuse_reg.h:650-659`
/// (`EFUSE_WDT_DELAY_SEL`, one bit).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stage0Hold(u32);

impl Stage0Hold {
    /// The hold of `ticks`, or `None` when the word cannot carry it.
    pub const fn of(ticks: SlowTicks) -> Option<Self> {
        let [low0, low1, low2, low3, high0, high1, high2, high3] = (ticks.0 >> 1).to_le_bytes();
        if u32::from_le_bytes([high0, high1, high2, high3]) == 0 {
            Some(Self(u32::from_le_bytes([low0, low1, low2, low3])))
        } else {
            None
        }
    }
}

/// Stage 1's hold: how long the watchdog waits after stage 0's action
/// before stage 1's, in the slow clock's ticks. The hardware counts the word
/// as it is: only stage 0's is doubled.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rwdt_ll.h:125-128` (`config2 = timeout_ticks`);
/// the register evidence `HW_S31_WATCHDOG_TWO_STAGES_20261224`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stage1Hold(u32);

impl Stage1Hold {
    /// The hold of `ticks`, or `None` when the word cannot carry it.
    pub const fn of(ticks: SlowTicks) -> Option<Self> {
        let [low0, low1, low2, low3, high0, high1, high2, high3] = ticks.0.to_le_bytes();
        if u32::from_le_bytes([high0, high1, high2, high3]) == 0 {
            Some(Self(u32::from_le_bytes([low0, low1, low2, low3])))
        } else {
            None
        }
    }
}

/// Stage 0: its action follows its hold after the last feed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stage0 {
    pub hold: Stage0Hold,
    pub action: StageAction,
}

/// Stage 1: its action follows its hold after stage 0's, unless the
/// watchdog was fed or armed anew by then. A reset of the HP system leaves
/// the watchdog counting, one of the RTC domain ends it.
///
/// SOURCE: the register evidence `HW_S31_WATCHDOG_TWO_STAGES_20261224`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stage1 {
    pub hold: Stage1Hold,
    pub action: StageAction,
}

/// The RTC watchdog as found: armed or not, as the earlier stage or its
/// own [`ArmedRtcWatchdog::disarm`] left it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct RtcWatchdog<P: Placement> {
    words: registers::Watchdog<P>,
}

/// The armed RTC watchdog: its stages follow the last feed. Whoever owns it
/// feeds it.
///
/// Its end does not disarm it: a watchdog's safe end is armed, and the
/// paths of failure rest on it to reset the chip. Its take-down is
/// [`disarm`](Self::disarm), which its owner calls where the watchdog's
/// work ends.
#[must_use = "the armed RTC watchdog resets the chip unless it is fed"]
pub struct ArmedRtcWatchdog<P: Placement> {
    words: registers::Watchdog<P>,
}

impl<P: Placement> RtcWatchdog<P> {
    /// The device over its part, untouched.
    pub const fn new(words: registers::Watchdog<P>) -> Self {
        Self { words }
    }

    /// Arm the watchdog: the key, the holds, both stages' actions, a feed,
    /// then the enable with the flash boot protection cleared, and the lock.
    /// The holds are in place before the feed and the enable comes last.
    /// Without a `second` stage, stage 1 is off, whatever it was. It stands still while the chip
    /// sleeps, as behind its reset, until [`ArmedRtcWatchdog::count_in_sleep`].
    ///
    /// SOURCE(esp32s31): ESP-IDF 4d80c1b2 `bootloader_init.c:92-98`
    /// (`wdt_hal_config_stage(WDT_STAGE0, …)`, then `wdt_hal_enable`, which
    /// feeds and sets `WDT_EN`, `wdt_hal_iram.c`).
    pub fn arm(mut self, first: Stage0, second: Option<Stage1>) -> ArmedRtcWatchdog<P> {
        self.unlock();
        self.words.modify_config1(|w| {
            w.set_wdt_stg0_hold(first.hold.0);
        });
        if let Some(second) = second {
            self.words.modify_config2(|w| {
                w.set_wdt_stg1_hold(second.hold.0);
            });
        }
        self.words.modify_config0(|w| {
            w.set_wdt_pause_in_slp(WatchdogPause::Paused)
                .set_wdt_stg0(first.action)
                .set_wdt_stg1(second.map_or(StageAction::Off, |second| second.action));
        });
        self.words.trigger_feed_feed();
        self.words.modify_config0(|w| {
            w.set_wdt_en().clear_wdt_flashboot_mod_en();
        });
        self.lock();
        ArmedRtcWatchdog { words: self.words }
    }

    fn unlock(&mut self) {
        self.words.modify_wprotect(|w| {
            w.set_wdt_wkey(WdtWkey::Unlock);
        });
    }

    fn lock(&mut self) {
        self.words.modify_wprotect(|w| {
            w.set_wdt_wkey(WdtWkey::Lock);
        });
    }
}

impl<P: Placement> ArmedRtcWatchdog<P> {
    /// Restart the watchdog from stage 0: the key, the feed, the lock.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `rwdt_ll.h:265-268` (`rwdt_ll_feed`).
    pub fn feed(&mut self) {
        self.words.modify_wprotect(|w| {
            w.set_wdt_wkey(WdtWkey::Unlock);
        });
        self.words.trigger_feed_feed();
        self.words.modify_wprotect(|w| {
            w.set_wdt_wkey(WdtWkey::Lock);
        });
    }

    /// Have it count while the chip sleeps too, until it is armed anew: a sleep that nothing ends
    /// is then ended by its stages.
    ///
    /// A system reset did not end one, the RTC domain's did.
    ///
    /// SOURCE(esp32s31): ESP_IDF_4D80C1B2_S31_RWDT_LL_PAUSE_IN_SLEEP,
    /// HW_S31_WATCHDOG_ENDS_A_SLEEP_20270102.
    pub fn count_in_sleep(&mut self) {
        self.words.modify_wprotect(|w| {
            w.set_wdt_wkey(WdtWkey::Unlock);
        });
        self.words.modify_config0(|w| {
            w.set_wdt_pause_in_slp(WatchdogPause::Running);
        });
        self.words.modify_wprotect(|w| {
            w.set_wdt_wkey(WdtWkey::Lock);
        });
    }

    /// Disarm the watchdog: the key, the enable and the flash boot
    /// protection cleared in one store (the stage actions, the hold and the
    /// reset lengths kept), the lock.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `components/esp_system/startup_funcs.c:145-153`
    /// (`init_disable_rtc_wdt` clears `WDT_EN` alone, through
    /// `rwdt_ll_disable`) and `bootloader_init.c:86-89` (flash boot
    /// protection cleared alone).
    pub fn disarm(self) -> RtcWatchdog<P> {
        let mut watchdog = RtcWatchdog { words: self.words };
        watchdog.unlock();
        watchdog.words.modify_config0(|w| {
            w.clear_wdt_en().clear_wdt_flashboot_mod_en();
        });
        watchdog.lock();
        watchdog
    }
}

/// The super watchdog.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SuperWatchdog<P: Placement> {
    words: registers::SuperWatchdog<P>,
}

impl<P: Placement> SuperWatchdog<P> {
    /// The device over its part, untouched.
    pub const fn new(words: registers::SuperWatchdog<P>) -> Self {
        Self { words }
    }

    /// Let the hardware feed the watchdog: the key, the automatic feed set,
    /// the lock.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:118-123`
    /// (`bootloader_super_wdt_auto_feed` sets `SWD_AUTO_FEED_EN` alone).
    pub fn feed_automatically(&mut self) {
        self.words.modify_swd_wprotect(|w| {
            w.set_swd_wkey(SwdWkey::Unlock);
        });
        self.words.modify_swd_config(|w| {
            w.set_swd_auto_feed_en();
        });
        self.words.modify_swd_wprotect(|w| {
            w.set_swd_wkey(SwdWkey::Lock);
        });
    }
}
