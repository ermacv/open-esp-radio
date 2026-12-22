#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The L1 caches' driver at boot, over the caches' block
//! (`oer-chips-esp32s31-ip-cache-block`): the order of its operations and
//! their waits, each a named boot wait under the boot's deadline.
//!
//! - **The take** ([`take`]): autoload off is the known state of the three
//!   caches, compared once; one that is on is turned off in all three.
//!   Neither the ROM's suspension nor what runs under it meets a cache that
//!   loads ahead by itself, so a suspension saves and restarts nothing.
//! - **The suspension** ([`suspend`]): a core's instruction fetch stopped
//!   around what the flash may not meet, by the ROM's
//!   `Cache_Suspend_L1_CORE0_ICache` (or `CORE1`) with each unbounded poll
//!   of the ROM's a named wait: the bus shut; the autoload, the preload, the
//!   sync engine and the lock engine awaited; the cache frozen in mode 0,
//!   the freeze awaited, the cache thawed, the thaw awaited. What it gives,
//!   and what it does not, is [`Suspended`]'s. A wait that ran out leaves
//!   the cache thawed and the bus open.
//! - **The publication** ([`publish`]): code the boot copied through the
//!   data cache reaches instruction fetch once its lines are written back,
//!   twice, and the instruction caches' copies dropped. The caller executes
//!   `fence.i` before it fetches the range.
//! - **The second core's bus** ([`open_second_core`]): opened by the ROM's
//!   pair for that core's cache. Neither half touches the data cache, so the
//!   PSRAM lines the bootstrap wrote stay in it. ESP-IDF's
//!   `do_multicore_settings` instead disables every L1 cache around the bus
//!   change, which drops all their tags: it runs before PSRAM exists, while
//!   the bootstrap has written the runtime into PSRAM.
//!
//! SOURCE(esp32s31): the ROM's functions the block cites. ESP-IDF 4d80c1b2
//! `components/esp_rom/patches/esp_rom_cache_writeback_esp32p4_esp32s31.c:39-50`
//! (two writebacks), `components/esp_system/port/cpu_start.c:364-399`
//! (`do_multicore_settings`) and
//! `components/esp_rom/esp32s31/include/esp32s31/rom/cache.h:1014-1021`
//! (disabling a cache invalidates its tags).

#[cfg(test)]
extern crate std;

use oer_chips_esp32s31_ip_cache_block::{Autoload, Caches, Command};
pub use oer_chips_esp32s31_ip_cache_block::{
    CORE_0, CORE_1, InstructionCache, L1Cache, Lines, LinesRefused, Suspended,
};
use oer_chips_family_boot::{
    WaitFailure,
    cache::PublishedCode,
    wait::{BootDeadline, BootWait},
};
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;
use oer_portable_time::Duration;

#[cfg(test)]
mod tests;

/// The wait of a name and a bound, checked as the build runs.
macro_rules! wait {
    ($name:literal, $bound:expr) => {
        const {
            match BootWait::new($name, $bound) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        }
    };
}

/// A suspension's waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SuspendWaits {
    /// The cache's autoload ended.
    pub autoload: BootWait,
    /// The cache's preload ended.
    pub preload: BootWait,
    /// The sync engine idle.
    pub sync: BootWait,
    /// The lock engine idle.
    pub lock: BootWait,
    /// The freeze in effect.
    pub freeze: BootWait,
    /// The thaw in effect.
    pub thaw: BootWait,
}

/// The suspension's waits: each replaces an unbounded poll of the pinned
/// rev0 ROM's `Cache_Suspend_L1_CORE0_ICache` and its callees, and the same
/// polls of `Cache_Suspend_L1_CORE1_ICache`. The bounds are ours.
pub const SUSPEND: SuspendWaits = SuspendWaits {
    autoload: wait!("icache-autoload", Duration::from_millis(1)),
    preload: wait!("icache-preload", Duration::from_millis(1)),
    sync: wait!("cache-sync-idle", Duration::from_millis(50)),
    lock: wait!("cache-lock-idle", Duration::from_millis(1)),
    freeze: wait!("icache-freeze", Duration::from_millis(1)),
    thaw: wait!("icache-thaw", Duration::from_millis(1)),
};

/// One sync command over a range of at most the stage-two image. ESP-IDF
/// 4d80c1b2
/// `components/esp_rom/patches/esp_rom_cache_writeback_esp32p4_esp32s31.c:39-50`
/// polls `SYNC_DONE` without a limit; the bound is ours.
pub const SYNC: BootWait = wait!("cache-sync", Duration::from_millis(50));

/// How the caches were found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CachesStart {
    /// No cache loaded ahead: nothing was written.
    Kept,
    /// Autoload was on in at least one: it was turned off in all three.
    AutoloadStopped,
}

impl CachesStart {
    /// Its word in the boot's line.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::AutoloadStopped => "autoload-stopped",
        }
    }
}

/// Take the caches: autoload off in all three.
pub fn take<P: Placement>(cache: &mut L1Cache<P>) -> CachesStart {
    match cache.autoload() {
        Autoload::Off => CachesStart::Kept,
        Autoload::On => {
            cache.stop_autoload();
            CachesStart::AutoloadStopped
        }
    }
}

/// Suspend `CORE`'s instruction fetch through `cache` until the returned
/// guard ends. The caller runs from memory the cache does not serve.
///
/// # Errors
///
/// The first wait that ran out: the cache is thawed and the bus open.
pub fn suspend<'a, const CORE: usize, P: Placement, C: Clock + ?Sized>(
    cache: InstructionCache<'a, CORE, P>,
    waits: &SuspendWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<Suspended<'a, CORE, P>, WaitFailure> {
    let shut = cache.shut();
    let shut = deadline.carry(waits.autoload, shut, |shut| shut.autoload_ended())?;
    let shut = deadline.carry(waits.preload, shut, |shut| shut.preload_ended())?;
    let shut = deadline.carry(waits.sync, shut, |shut| shut.sync_idle())?;
    let quiet = deadline.carry(waits.lock, shut, |shut| shut.lock_idle())?;
    let thawing = quiet
        .freeze(|freezing| deadline.carry(waits.freeze, freezing, |freezing| freezing.frozen()))?;
    deadline.carry(waits.thaw, thawing, |thawing| thawing.thawed())
}

/// Publish `lines` to instruction fetch, each command's start and end
/// awaited by `wait`.
///
/// # Errors
///
/// The wait that ran out: no command follows it.
pub fn publish<P: Placement, C: Clock + ?Sized>(
    cache: &mut L1Cache<P>,
    lines: Lines,
    wait: BootWait,
    deadline: &BootDeadline<'_, C>,
) -> Result<PublishedCode, WaitFailure> {
    for (command, caches) in [
        (Command::Writeback, Caches::Data),
        (Command::Writeback, Caches::Data),
        (Command::Invalidate, Caches::Instruction),
    ] {
        let idle = deadline.carry(wait, cache.sync_engine(), |engine| engine.idle())?;
        let running = deadline.carry(wait, idle, |idle| idle.start(command, caches, lines))?;
        let _ended = deadline.carry(wait, running, |running| running.ended())?;
    }
    Ok(PublishedCode::after_sync(lines.start(), lines.bytes()))
}

/// Open the second core's instruction bus to its cache, by that cache's
/// suspension and its end, which is what opens the bus: the cache holds
/// nothing at work as its core comes to it.
///
/// A wait that ran out leaves the bus open as well: the boot stops there,
/// and the second core never starts.
///
/// # Errors
///
/// The first wait that ran out.
pub fn open_second_core<P: Placement, C: Clock + ?Sized>(
    cache: &mut L1Cache<P>,
    waits: &SuspendWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), WaitFailure> {
    suspend(cache.instruction_cache::<CORE_1>(), waits, deadline).map(drop)
}
