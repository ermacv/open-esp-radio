#![no_std]
#![forbid(unsafe_code)]

//! The L1 caches (`CACHE`): the device [`L1Cache`] over the PAC's
//! `CacheBoot` part. Core 0's and core 1's instruction caches and the one
//! data cache share its words, so it is their one writer and lends what a
//! caller needs of them:
//!
//! - **The data cache's arbitration** ([`L1Cache::arbitrate`]): how it picks
//!   among the buses that wait for it.
//! - **Autoload** ([`L1Cache::autoload`], [`L1Cache::stop_autoload`]): the
//!   loads each of the three caches makes ahead of its core's. A program that runs from the PSRAM with the
//!   instruction caches' on faults (HW_S31_ICACHE_AUTOLOAD_FAULTS_20261229), so there is no call for it.
//! - **A core's instruction fetch suspended**
//!   ([`InstructionCache::shut`]): the core's instruction bus shut, by a
//!   guard whose end opens it. Its states follow the ROM's suspension, each poll
//!   giving the next state or the same one back: [`Shut`], the loads and
//!   the engines awaited ([`AutoloadEnded`], [`PreloadEnded`],
//!   [`SyncIdle`]), [`Quiet`], the cache frozen and thawed ([`Freezing`],
//!   [`Frozen`], [`Thawing`]) and [`Suspended`]. The freeze is a guard
//!   inside the bus's: its end thaws the cache.
//! - **The sync engine** ([`L1Cache::sync_engine`]): one [`Work`] over whole
//!   lines at a time, [`SyncEngine::idle`], [`Idle::over`], [`Ready::start`]
//!   and [`Running::ended`], which gives the work back. A work names what it
//!   may lose: a write-back ([`WriteBack`]) and a drop from the instruction
//!   caches ([`DropInstructions`]) nothing; a drop from the data cache what
//!   was written and not written back, so it takes the memory itself
//!   ([`Discarded`]), or lines nothing can write ([`FlashLines`]).
//!
//! The L1 cache's access counters are a device of their own, [`CacheCounters`](counters::CacheCounters),
//! over words that no other owner writes.
//!
//! SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
//! a52ad751...ab87), Blobray function records of
//! `Cache_Suspend_L1_CORE0_ICache` @0x2f8027dc and its default-table
//! callees `Cache_Suspend_L1_CORE0_ICache_Autoload` @0x2f801ca2,
//! `Cache_Freeze_L1_ICache0_Enable` @0x2f801d5c (argument 0),
//! `Cache_Freeze_L1_ICache0_Disable` @0x2f801d82;
//! `Cache_Resume_L1_CORE0_ICache` @0x2f8027c6; the same functions of core 1:
//! `Cache_Suspend_L1_CORE1_ICache` @0x2f8028c2 and
//! `Cache_Resume_L1_CORE1_ICache` @0x2f8028ac with their callees through
//! `rom_cache_internal_table_ptr` (initially
//! `rom_default_cache_internal_table` @0x2f8487e4: +28
//! `Cache_Suspend_L1_CORE1_ICache_Autoload` @0x2f801cc6, +52
//! `Cache_Freeze_L1_ICache1_Enable` @0x2f801d94 with argument 0, +56
//! `Cache_Freeze_L1_ICache1_Disable` @0x2f801dbe). Fields: ESP-IDF 4d80c1b2
//! `components/soc/esp32s31/register/soc/cache_reg.h:16-22`
//! (`L1_ICACHE_SHUT_IBUS0`), `:805-829` (`L1_ICACHE0_FREEZE_EN`, `_MODE`,
//! `_DONE`), `:1496-1520` (`LOCK_DONE`), `:1574-1660` (`SYNC_CTRL`,
//! `SYNC_MAP`, `SYNC_ADDR`, `SYNC_SIZE`), `:1672-1684`
//! (`L1_ICACHE0_PRELOAD_DONE`), `:2049-2061` (`L1_ICACHE0_AUTOLOAD_ENA`,
//! `_DONE`), `:2548` (`L1_DCACHE_AUTOLOAD_ENA`).

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Fence, Placement};
use oer_portable_values_bounded::bits::U32;
/// The model's names of the data cache's arbitration, and of an instruction bus's
/// access to its cache.
pub use oer_soc_espressif_esp32s31_pac::cache::dictionaries::{CacheArbitration, IbusAccess};
use oer_soc_espressif_esp32s31_pac::{
    cache::{CacheBoot, LINE_BYTES},
    dictionaries::{L1Cache as Cache, L1CacheMap},
    instances,
};

use oer_soc_espressif_esp32s31_knowledge::memory::FLASH_XIP;

pub mod counters;
#[cfg(test)]
mod tests;

/// The caches' place in the chip: their instance's base.
pub type Placed = At<instances::Cache>;

/// The boot hart's core, whose instruction bus is bus 0.
pub const CORE_0: usize = 0;
/// The second core, whose instruction bus is bus 1.
pub const CORE_1: usize = 1;

/// The L1 caches' device.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct L1Cache<P: Placement = Placed> {
    words: CacheBoot<P>,
}

/// Whether a cache loads lines ahead by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Autoload {
    /// Off in both instruction caches and in the data cache.
    Off,
    /// On in at least one of them.
    On,
}

impl<P: Placement> L1Cache<P> {
    /// The device over its part, untouched.
    pub const fn new(words: CacheBoot<P>) -> Self {
        Self { words }
    }

    /// Have the data cache pick by `arbitration` among the buses that wait for it. The
    /// cache may be at work: the loader writes the word so.
    ///
    /// SOURCE(esp32s31): ESP_IDF_4D80C1B2_S31_CACHE_ARBITRATION.
    pub fn arbitrate(&mut self, arbitration: CacheArbitration) {
        self.words.modify_l1_dcache_ctrl(|w| {
            w.set_l1_dcache_arbitration(arbitration);
        });
    }

    /// Have each instruction cache pick by `arbitration`, as
    /// [`arbitrate`](Self::arbitrate) the data cache.
    ///
    /// SOURCE(esp32s31): ESP_IDF_4D80C1B2_S31_CACHE_ARBITRATION.
    pub fn arbitrate_instructions(&mut self, arbitration: CacheArbitration) {
        self.words.modify_l1_icache_ctrl(|w| {
            w.set_l1_icache_arbitration(arbitration);
        });
    }

    /// MEASURE (770/16): critical word first and early restart, of the instruction caches and of the data cache.
    #[inline(always)]
    pub fn order_of_a_line(&mut self, code: [bool; 2], data: [bool; 2]) {
        self.words.modify_l1_cache_wrap_around_ctrl(|w| {
            w.assign_l1_icache0_wrap(code[0])
                .assign_l1_icache1_wrap(code[0])
                .assign_l1_dcache_wrap(data[0]);
        });
        self.words.modify_l1_cache_miss_access_ctrl(|w| {
            w.assign_l1_icache0_miss_disable_access(code[1])
                .assign_l1_icache1_miss_disable_access(code[1])
                .assign_l1_cache_miss_disable_access(data[1]);
        });
    }

    /// MEASURE (770/16): claim `size` octets of whole lines at `address` in the data cache, without their fetch where
    /// `unread`. Whether it ended within its polls.
    #[inline(always)]
    pub fn claim(&mut self, address: u32, size: u32, unread: bool) -> bool {
        self.words.modify_l1_dcache_preload_addr(|w| {
            w.set_l1_dcache_preload_addr(address);
        });
        self.words.modify_l1_dcache_preload_size(|w| {
            w.set_l1_dcache_preload_size(U32::field::<0>(size));
        });
        self.words.modify_l1_dcache_preload_ctrl(|w| {
            w.assign_l1_dcache_preload_mode(unread)
                .set_l1_dcache_preload_ena();
        });
        for _ in 0..100_000 {
            if self
                .words
                .read_l1_dcache_preload_ctrl()
                .l1_dcache_preload_done()
            {
                return true;
            }
        }
        false
    }

    /// MEASURE (770/17): the bits 7:5 of instruction cache 0's autoload word, written and read back.
    pub fn ahead_bits(&mut self, bits: oer_portable_values_bounded::bits::U32<3>) -> u32 {
        self.words.modify_l1_icache0_autoload_ctrl(|w| {
            w.set_l1_icache0_autoload_bits_7_5(bits);
        });
        self.words
            .read_l1_icache0_autoload_ctrl()
            .l1_icache0_autoload_bits_7_5()
            .get()
    }

    /// MEASURE (770/17): instruction cache 0's autoload is off, and what it began has ended.
    pub fn ahead_off(&mut self) -> bool {
        self.words.modify_l1_icache0_autoload_ctrl(|w| {
            w.clear_l1_icache0_autoload_ena();
        });
        self.words.modify_l1_icache1_autoload_ctrl(|w| {
            w.clear_l1_icache1_autoload_ena();
        });
        (0..100_000).any(|_| {
            self.words
                .read_l1_icache0_autoload_ctrl()
                .l1_icache0_autoload_done()
        })
    }

    /// Whether autoload is on in any of the three caches. It writes nothing.
    pub fn autoload(&self) -> Autoload {
        let core_0 = self
            .words
            .read_l1_icache0_autoload_ctrl()
            .l1_icache0_autoload_ena();
        let core_1 = self
            .words
            .read_l1_icache1_autoload_ctrl()
            .l1_icache1_autoload_ena();
        let data = self
            .words
            .read_l1_dcache_autoload_ctrl()
            .l1_dcache_autoload_ena();
        if core_0 || core_1 || data {
            Autoload::On
        } else {
            Autoload::Off
        }
    }

    /// MEASURE (757/11): both instruction caches load ahead, upwards, over one stretch, in the ROM's order.
    ///
    /// SOURCE(esp32s31): `pin:esp32s31/rom::Cache_Config_L1_CORE0_ICache_Autoload` @0x2f8021fa,
    /// `Cache_Enable_L1_CORE0_ICache_Autoload` @0x2f8022a6, and those of core 1.
    pub fn load_ahead(
        &mut self,
        address: u32,
        size: u32,
        trigger: oer_portable_values_bounded::bits::U32<2>,
    ) {
        use oer_portable_values_bounded::bits::U32;
        let w = &mut self.words;
        w.modify_l1_icache0_autoload_sct0_addr(|w| {
            w.set_l1_icache0_autoload_sct0_addr(address);
        });
        w.modify_l1_icache0_autoload_sct0_size(|w| {
            w.set_l1_icache0_autoload_sct0_size(U32::field::<0>(size));
        });
        w.modify_l1_icache0_autoload_sct1_addr(|w| {
            w.set_l1_icache0_autoload_sct1_addr(0);
        });
        w.modify_l1_icache0_autoload_sct1_size(|w| {
            w.set_l1_icache0_autoload_sct1_size(U32::ZERO);
        });
        w.modify_l1_icache0_autoload_ctrl(|w| {
            w.clear_l1_icache0_autoload_order();
        });
        w.modify_l1_icache0_autoload_ctrl(|w| {
            w.set_l1_icache0_autoload_trigger_mode(trigger);
        });
        w.modify_l1_icache0_autoload_ctrl(|w| {
            w.set_l1_icache0_autoload_sct0_ena();
        });
        w.modify_l1_icache0_autoload_ctrl(|w| {
            w.clear_l1_icache0_autoload_sct1_ena();
        });
        w.modify_l1_icache0_autoload_ctrl(|w| {
            w.set_l1_icache0_autoload_ena();
        });
        w.modify_l1_icache1_autoload_sct0_addr(|w| {
            w.set_l1_icache1_autoload_sct0_addr(address);
        });
        w.modify_l1_icache1_autoload_sct0_size(|w| {
            w.set_l1_icache1_autoload_sct0_size(U32::field::<0>(size));
        });
        w.modify_l1_icache1_autoload_sct1_addr(|w| {
            w.set_l1_icache1_autoload_sct1_addr(0);
        });
        w.modify_l1_icache1_autoload_sct1_size(|w| {
            w.set_l1_icache1_autoload_sct1_size(U32::ZERO);
        });
        w.modify_l1_icache1_autoload_ctrl(|w| {
            w.clear_l1_icache1_autoload_order();
        });
        w.modify_l1_icache1_autoload_ctrl(|w| {
            w.set_l1_icache1_autoload_trigger_mode(trigger);
        });
        w.modify_l1_icache1_autoload_ctrl(|w| {
            w.set_l1_icache1_autoload_sct0_ena();
        });
        w.modify_l1_icache1_autoload_ctrl(|w| {
            w.clear_l1_icache1_autoload_sct1_ena();
        });
        w.modify_l1_icache1_autoload_ctrl(|w| {
            w.set_l1_icache1_autoload_ena();
        });
    }

    /// Turn autoload off in the three caches. A load it began may still run:
    /// a suspension awaits its own cache's.
    pub fn stop_autoload(&mut self) {
        self.words.modify_l1_icache0_autoload_ctrl(|w| {
            w.clear_l1_icache0_autoload_ena();
        });
        self.words.modify_l1_icache1_autoload_ctrl(|w| {
            w.clear_l1_icache1_autoload_ena();
        });
        self.words.modify_l1_dcache_autoload_ctrl(|w| {
            w.clear_l1_dcache_autoload_ena();
        });
    }

    /// `CORE`'s instruction cache, lent. A core the chip does not have does
    /// not build.
    pub const fn instruction_cache<const CORE: usize>(&mut self) -> InstructionCache<'_, CORE, P> {
        InstructionCache {
            words: &mut self.words,
        }
    }

    /// The sync engine every cache shares.
    pub const fn sync_engine(&mut self) -> SyncEngine<'_, P> {
        SyncEngine {
            words: &mut self.words,
        }
    }
}

/// `CORE`'s instruction cache and the core's bus to it, lent.
pub struct InstructionCache<'a, const CORE: usize, P: Placement = Placed> {
    words: &'a mut CacheBoot<P>,
}

impl<'a, const CORE: usize, P: Placement> InstructionCache<'a, CORE, P> {
    /// The core's instruction bus as its word reads now.
    pub fn bus(&self) -> IbusAccess {
        bus::<CORE, P>(self.words)
    }

    /// Shut the core's instruction bus: the core starts no fetch through its
    /// instruction cache until the guard ends, so the caller runs from
    /// memory the cache does not serve.
    pub fn shut(self) -> Shut<'a, CORE, P> {
        let shut = Shut { words: self.words };
        set_bus::<CORE, P>(shut.words, IbusAccess::Disabled);
        shut
    }
}

/// The core a function is built for, one of the chip's.
const fn core<const CORE: usize>() -> Core {
    const {
        match CORE {
            CORE_0 => Core::Zero,
            CORE_1 => Core::One,
            _ => panic!("the chip has cores 0 and 1"),
        }
    }
}

/// The chip's cores, by whose words a function of one core goes.
#[derive(Clone, Copy)]
enum Core {
    Zero,
    One,
}

fn bus<const CORE: usize, P: Placement>(words: &CacheBoot<P>) -> IbusAccess {
    let word = words.read_l1_icache_ctrl();
    match core::<CORE>() {
        Core::Zero => word.l1_icache_shut_ibus0(),
        Core::One => word.l1_icache_shut_ibus1(),
    }
}

fn set_bus<const CORE: usize, P: Placement>(words: &mut CacheBoot<P>, access: IbusAccess) {
    words.modify_l1_icache_ctrl(|w| {
        match core::<CORE>() {
            Core::Zero => w.set_l1_icache_shut_ibus0(access),
            Core::One => w.set_l1_icache_shut_ibus1(access),
        };
    });
}

/// `CORE`'s instruction bus, shut. A guard: its end opens the bus.
#[must_use = "the bus opens again as the guard ends"]
pub struct Shut<'a, const CORE: usize, P: Placement> {
    words: &'a mut CacheBoot<P>,
}

/// The bus opened, by whichever way its scope ends, and its word read back:
/// the write has reached the cache before the next fetch.
///
/// SOURCE(esp32s31): the ROM's `Cache_Resume_L1_CORE0_ICache` opens the bus
/// by the same write; stand run
/// `evidence/711/2026-12-22-q3-bus-shut-run-2.md` (the code after the read
/// back, fetched over the opened bus, with no settle).
impl<const CORE: usize, P: Placement> Drop for Shut<'_, CORE, P> {
    fn drop(&mut self) {
        set_bus::<CORE, P>(self.words, IbusAccess::Enabled);
        let _ = bus::<CORE, P>(self.words);
    }
}

impl<'a, const CORE: usize, P: Placement> Shut<'a, CORE, P> {
    /// The cache's autoload ended.
    ///
    /// # Errors
    ///
    /// It runs: the guard, given back.
    pub fn autoload_ended(self) -> Result<AutoloadEnded<'a, CORE, P>, Self> {
        let ended = match core::<CORE>() {
            Core::Zero => self
                .words
                .read_l1_icache0_autoload_ctrl()
                .l1_icache0_autoload_done(),
            Core::One => self
                .words
                .read_l1_icache1_autoload_ctrl()
                .l1_icache1_autoload_done(),
        };
        if ended {
            Ok(AutoloadEnded(self))
        } else {
            Err(self)
        }
    }
}

/// The bus shut and the cache's autoload ended.
#[must_use = "the bus opens again as the guard ends"]
pub struct AutoloadEnded<'a, const CORE: usize, P: Placement>(Shut<'a, CORE, P>);

impl<'a, const CORE: usize, P: Placement> AutoloadEnded<'a, CORE, P> {
    /// The cache's preload ended.
    ///
    /// # Errors
    ///
    /// It runs: the guard, given back.
    pub fn preload_ended(self) -> Result<PreloadEnded<'a, CORE, P>, Self> {
        let words = &self.0.words;
        let ended = match core::<CORE>() {
            Core::Zero => words
                .read_l1_icache0_preload_ctrl()
                .l1_icache0_preload_done(),
            Core::One => words
                .read_l1_icache1_preload_ctrl()
                .l1_icache1_preload_done(),
        };
        if ended {
            Ok(PreloadEnded(self.0))
        } else {
            Err(self)
        }
    }
}

/// The bus shut and the cache's own loads ended.
#[must_use = "the bus opens again as the guard ends"]
pub struct PreloadEnded<'a, const CORE: usize, P: Placement>(Shut<'a, CORE, P>);

impl<'a, const CORE: usize, P: Placement> PreloadEnded<'a, CORE, P> {
    /// The sync engine idle.
    ///
    /// # Errors
    ///
    /// It runs: the guard, given back.
    pub fn sync_idle(self) -> Result<SyncIdle<'a, CORE, P>, Self> {
        if self.0.words.read_sync_ctrl().sync_done() {
            Ok(SyncIdle(self.0))
        } else {
            Err(self)
        }
    }
}

/// The bus shut, the cache's own loads ended and the sync engine idle.
#[must_use = "the bus opens again as the guard ends"]
pub struct SyncIdle<'a, const CORE: usize, P: Placement>(Shut<'a, CORE, P>);

impl<'a, const CORE: usize, P: Placement> SyncIdle<'a, CORE, P> {
    /// The lock engine idle.
    ///
    /// # Errors
    ///
    /// It runs: the guard, given back.
    pub fn lock_idle(self) -> Result<Quiet<'a, CORE, P>, Self> {
        if self.0.words.read_lock_ctrl().lock_done() {
            Ok(Quiet(self.0))
        } else {
            Err(self)
        }
    }
}

/// The bus shut and nothing at work on the cache.
#[must_use = "the bus opens again as the guard ends"]
pub struct Quiet<'a, const CORE: usize, P: Placement>(Shut<'a, CORE, P>);

impl<'a, const CORE: usize, P: Placement> Quiet<'a, CORE, P> {
    /// The cache frozen in mode 0 for as long as `until` takes to see the
    /// freeze in effect, then thawed.
    ///
    /// # Errors
    ///
    /// The failure of `until`: the cache is thawed and the bus open.
    pub fn freeze<E>(
        self,
        until: impl for<'f> FnOnce(Freezing<'f, CORE, P>) -> Result<Frozen<'f, CORE, P>, E>,
    ) -> Result<Thawing<'a, CORE, P>, E> {
        let freeze = Freeze {
            words: &mut *self.0.words,
        };
        freeze.words.modify_l1_cache_freeze_ctrl(|w| {
            match core::<CORE>() {
                Core::Zero => w.clear_l1_icache0_freeze_mode(),
                Core::One => w.clear_l1_icache1_freeze_mode(),
            };
        });
        freeze.words.modify_l1_cache_freeze_ctrl(|w| {
            match core::<CORE>() {
                Core::Zero => w.set_l1_icache0_freeze_en(),
                Core::One => w.set_l1_icache1_freeze_en(),
            };
        });
        drop(until(Freezing(freeze))?);
        Ok(Thawing(self.0))
    }
}

/// The cache's freeze. A guard: its end thaws the cache.
struct Freeze<'f, const CORE: usize, P: Placement> {
    words: &'f mut CacheBoot<P>,
}

impl<const CORE: usize, P: Placement> Freeze<'_, CORE, P> {
    fn in_effect(&self) -> bool {
        frozen::<CORE, P>(self.words)
    }
}

impl<const CORE: usize, P: Placement> Drop for Freeze<'_, CORE, P> {
    fn drop(&mut self) {
        self.words.modify_l1_cache_freeze_ctrl(|w| {
            match core::<CORE>() {
                Core::Zero => w.clear_l1_icache0_freeze_en(),
                Core::One => w.clear_l1_icache1_freeze_en(),
            };
        });
    }
}

/// Whether `CORE`'s freeze is in effect: its done flag follows the freeze
/// and the thaw.
fn frozen<const CORE: usize, P: Placement>(words: &CacheBoot<P>) -> bool {
    let word = words.read_l1_cache_freeze_ctrl();
    match core::<CORE>() {
        Core::Zero => word.l1_icache0_freeze_done(),
        Core::One => word.l1_icache1_freeze_done(),
    }
}

/// The cache's freeze asked for.
#[must_use = "the cache thaws as the guard ends"]
pub struct Freezing<'f, const CORE: usize, P: Placement>(Freeze<'f, CORE, P>);

impl<'f, const CORE: usize, P: Placement> Freezing<'f, CORE, P> {
    /// The freeze in effect.
    ///
    /// # Errors
    ///
    /// Not yet: the guard, given back.
    pub fn frozen(self) -> Result<Frozen<'f, CORE, P>, Self> {
        if self.0.in_effect() {
            Ok(Frozen { _freeze: self.0 })
        } else {
            Err(self)
        }
    }
}

/// The cache's freeze in effect.
#[must_use = "the cache thaws as the guard ends"]
pub struct Frozen<'f, const CORE: usize, P: Placement> {
    /// Its end thaws the cache.
    _freeze: Freeze<'f, CORE, P>,
}

/// The bus shut and the cache's thaw asked for, after a freeze in effect.
#[must_use = "the bus opens again as the guard ends"]
pub struct Thawing<'a, const CORE: usize, P: Placement>(Shut<'a, CORE, P>);

impl<'a, const CORE: usize, P: Placement> Thawing<'a, CORE, P> {
    /// The thaw in effect.
    ///
    /// # Errors
    ///
    /// Not yet: the guard, given back.
    pub fn thawed(self) -> Result<Suspended<'a, CORE, P>, Self> {
        if frozen::<CORE, P>(self.0.words) {
            Err(self)
        } else {
            Ok(Suspended(self.0))
        }
    }
}

/// `CORE`'s instruction fetch suspended, until this ends.
///
/// - It stops one core's instruction cache and nothing else: that core's
///   instruction bus is shut, its cache's own loads ended, and the shared
///   sync and lock engines were idle. The other core has its own bus, cache
///   and suspension.
/// - The data cache runs on: a load or a store through the data bus, from
///   either core, still reaches the flash and the PSRAM.
/// - It does not prove the flash controller free. The controller answers
///   that itself (`ip/spi-mem-c`, `Closed::drained`).
/// - What it gives: until this ends the core starts no new instruction fetch
///   through the cache. Its holder runs from SRAM.
///
/// Only the whole sequence makes it:
///
/// ```compile_fail,E0599
/// # use oer_soc_espressif_esp32s31_ip_cache_block::{CORE_0, L1Cache, Suspended, Placed};
/// fn hasty(cache: &mut L1Cache) -> Option<Suspended<'_, CORE_0, Placed>> {
///     cache.instruction_cache::<CORE_0>().shut().thawed().ok() // nothing awaited, nothing frozen
/// }
/// ```
#[must_use = "fetch resumes as the guard ends"]
pub struct Suspended<'a, const CORE: usize, P: Placement>(Shut<'a, CORE, P>);

impl<const CORE: usize, P: Placement> Suspended<'_, CORE, P> {
    /// The core's instruction bus as its word reads now.
    pub fn instruction_bus(&self) -> IbusAccess {
        bus::<CORE, P>(self.0.words)
    }
}

/// Whole cache lines, at least one and no more than a command takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lines {
    start: u32,
    size: U32<28>,
}

/// Why a range of bytes names no lines a command takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinesRefused {
    /// No byte.
    Empty,
    /// It ends past the address space.
    Overflow,
    /// More bytes than the engine's size field holds.
    TooLarge,
}

impl Lines {
    /// The lines that hold the `len` bytes from `start`.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/soc/esp32s31/register/soc/cache_reg.h:1643-1660`
    /// (`SYNC_SIZE`, 28 bits).
    ///
    /// # Errors
    ///
    /// No byte, or more than a command takes.
    pub const fn cover(start: u32, len: u32) -> Result<Self, LinesRefused> {
        const LAST_BYTE: u32 = const {
            if !LINE_BYTES.is_power_of_two() {
                panic!("a cache line is a power of two");
            }
            LINE_BYTES - 1
        };
        if len == 0 {
            return Err(LinesRefused::Empty);
        }
        let Some(end) = start.checked_add(len) else {
            return Err(LinesRefused::Overflow);
        };
        let Some(end) = end.checked_add(LAST_BYTE) else {
            return Err(LinesRefused::Overflow);
        };
        let start = start & !LAST_BYTE;
        // The end lies past the start: it held at least one byte more.
        match U32::new((end & !LAST_BYTE).wrapping_sub(start)) {
            Ok(size) => Ok(Self { start, size }),
            Err(_) => Err(LinesRefused::TooLarge),
        }
    }

    /// The first line's first byte.
    pub const fn start(self) -> u32 {
        self.start
    }

    /// The lines' bytes.
    pub const fn bytes(self) -> u32 {
        self.size.get()
    }
}

/// The line, in a module of its own: the derive's expansion is the one place
/// its lint attribute covers.
#[expect(
    clippy::disallowed_macros,
    reason = "bytemuck's derive asserts the layout at build time"
)]
mod line {
    use super::LINE_BYTES;

    /// One line of the data cache as memory: its bytes, aligned to
    /// themselves, so a slice of lines shares no line with another value.
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    #[repr(C, align(64))]
    pub struct Line([u8; LINE_BYTES as usize]);
}
pub use line::Line;

const _: () = {
    if size_of::<Line>() != LINE_BYTES as usize || align_of::<Line>() != LINE_BYTES as usize {
        panic!("a line of memory is a line of the cache");
    }
};

/// What the sync engine is asked to do: [`WriteBack`], [`DropInstructions`],
/// [`Discarded`] or [`FlashLines`]. No other type is one.
///
/// Neither an address with a length nor lines alone drop anything from the
/// data cache:
///
/// ```compile_fail,E0277
/// # use oer_soc_espressif_esp32s31_ip_cache_block::{Idle, Lines, Placed};
/// fn forget(engine: Idle<'_, Placed>, lines: Lines) {
///     let _ = engine.over(lines);
/// }
/// ```
pub trait Work: asked::Asked {}

mod asked {
    use super::{L1CacheMap, Lines};

    /// A command of the engine.
    #[derive(Clone, Copy)]
    pub enum Command {
        WriteBack,
        Invalidate,
    }

    /// The command a work asks for. Private: a type of another crate's could
    /// name memory it does not own.
    pub trait Asked {
        const COMMAND: Command;
        const CACHES: L1CacheMap;
        fn lines(&mut self) -> Lines;
    }
}
use asked::{Asked, Command};

const DATA: L1CacheMap = L1CacheMap::EMPTY.with(Cache::Data);

/// The data cache's dirty lines of these written back to memory. They stay in
/// the cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WriteBack(pub Lines);

impl Work for WriteBack {}
impl Asked for WriteBack {
    const COMMAND: Command = Command::WriteBack;
    const CACHES: L1CacheMap = DATA;
    fn lines(&mut self) -> Lines {
        self.0
    }
}

/// These lines dropped from both cores' instruction caches, which hold no
/// written byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DropInstructions(pub Lines);

impl Work for DropInstructions {}
impl Asked for DropInstructions {
    const COMMAND: Command = Command::Invalidate;
    const CACHES: L1CacheMap = L1CacheMap::EMPTY
        .with(Cache::Instruction0)
        .with(Cache::Instruction1);
    fn lines(&mut self) -> Lines {
        self.0
    }
}

/// Memory whose content its owner gives up: its lines are dropped from the
/// data cache, and with them what was written and not written back. After the
/// end it holds what the memory behind the cache holds.
///
/// The one reference to the memory goes in, and comes back with the command's
/// end ([`Running::ended`]), so nobody reads or writes it while the engine
/// drops its lines:
///
/// ```compile_fail,E0499
/// # use oer_soc_espressif_esp32s31_ip_cache_block::{Discarded, Idle, Line, Placed};
/// fn hasty(engine: Idle<'_, Placed>, memory: &'static mut [Line], zero: Line) {
///     let Ok(given) = Discarded::new(memory) else { return };
///     let _running = engine.over(given).start();
///     memory.fill(zero); // the engine has it
/// }
/// ```
///
/// A shorter loan would end while the command runs, and a slice of bytes may
/// begin or end inside another value's line:
///
/// ```compile_fail
/// # use oer_soc_espressif_esp32s31_ip_cache_block::{Discarded, Line};
/// fn short(memory: &mut [Line]) {
///     let _ = Discarded::new(memory); // not for good
/// }
/// ```
///
/// ```compile_fail,E0308
/// # use oer_soc_espressif_esp32s31_ip_cache_block::Discarded;
/// fn shared(memory: &'static mut [u8]) {
///     let _ = Discarded::new(memory);
/// }
/// ```
pub struct Discarded(&'static mut [Line]);

/// Memory no command takes, given back, and why.
pub struct NotDiscarded {
    /// Why.
    pub refused: LinesRefused,
    /// The memory.
    pub memory: &'static mut [Line],
}

impl Discarded {
    /// Give up `memory`'s content.
    ///
    /// # Errors
    ///
    /// No line, or more than a command takes: the memory, given back.
    pub fn new(memory: &'static mut [Line]) -> Result<Self, NotDiscarded> {
        let refused = match u32::try_from(size_of_val(memory)).map(U32::<28>::new) {
            Ok(Ok(size)) if size.get() != 0 => return Ok(Self(memory)),
            Ok(Ok(_)) => LinesRefused::Empty,
            Ok(Err(_)) | Err(_) => LinesRefused::TooLarge,
        };
        Err(NotDiscarded { refused, memory })
    }

    /// The memory.
    pub fn into_memory(self) -> &'static mut [Line] {
        self.0
    }
}

impl Work for Discarded {}
impl Asked for Discarded {
    const COMMAND: Command = Command::Invalidate;
    const CACHES: L1CacheMap = DATA;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "an address and a size of the chip have 32 bits"
    )]
    fn lines(&mut self) -> Lines {
        // Whole lines by their type. `new` held the size below the field's
        // end: nothing is cut. The engine
        // changes the memory behind this pointer, so its provenance is
        // exposed to the fences' machine code.
        Lines {
            start: self.0.as_mut_ptr().expose_provenance() as u32,
            size: U32::field::<0>(size_of_val(self.0) as u32),
        }
    }
}

/// Whole lines of the flash's window. No store reaches the window, so none of
/// its lines is ever dirty and a drop loses nothing.
///
/// SOURCE: `soc/espressif/esp32s31/facts/chip.toml`, `[memory] flash-xip`,
/// `rx`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashLines(Lines);

/// Why a range of bytes names no lines of the flash's window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashLinesRefused {
    /// It names no lines a command takes.
    Lines(LinesRefused),
    /// A byte of it lies outside the window.
    OutsideFlash,
}

impl FlashLines {
    /// The lines that hold the `len` bytes from `start`.
    ///
    /// # Errors
    ///
    /// No lines a command takes, or a byte outside the flash's window.
    pub const fn cover(start: u32, len: u32) -> Result<Self, FlashLinesRefused> {
        const {
            if !FLASH_XIP.start.is_multiple_of(LINE_BYTES)
                || !FLASH_XIP.end.is_multiple_of(LINE_BYTES)
            {
                panic!("the flash's window is whole lines");
            }
        }
        let lines = match Lines::cover(start, len) {
            Ok(lines) => lines,
            Err(refused) => return Err(FlashLinesRefused::Lines(refused)),
        };
        // `cover` held the lines' end below 2^32.
        if lines.start < FLASH_XIP.start || lines.start.wrapping_add(lines.bytes()) > FLASH_XIP.end
        {
            return Err(FlashLinesRefused::OutsideFlash);
        }
        Ok(Self(lines))
    }
}

impl Work for FlashLines {}
impl Asked for FlashLines {
    const COMMAND: Command = Command::Invalidate;
    const CACHES: L1CacheMap = DATA;
    fn lines(&mut self) -> Lines {
        self.0
    }
}

/// The sync engine every cache shares, lent.
pub struct SyncEngine<'a, P: Placement = Placed> {
    words: &'a mut CacheBoot<P>,
}

impl<'a, P: Placement> SyncEngine<'a, P> {
    /// The engine with no command running.
    ///
    /// # Errors
    ///
    /// A command runs: the engine, given back.
    pub fn idle(self) -> Result<Idle<'a, P>, Self> {
        let control = self.words.read_sync_ctrl();
        if control.invalidate_ena()
            || control.clean_ena()
            || control.writeback_ena()
            || control.writeback_invalidate_ena()
        {
            Err(self)
        } else {
            Ok(Idle(self))
        }
    }
}

/// The engine while no command runs: it takes its next work.
#[must_use = "an idle engine starts nothing until it is started"]
pub struct Idle<'a, P: Placement>(SyncEngine<'a, P>);

impl<'a, P: Placement> Idle<'a, P> {
    /// Give the engine `work`. Nothing is written yet.
    pub fn over<W: Work>(self, work: W) -> Ready<'a, W, P> {
        Ready {
            engine: self.0,
            work,
        }
    }
}

/// The idle engine with its work.
#[must_use = "the work is done once it is started"]
pub struct Ready<'a, W: Work, P: Placement> {
    engine: SyncEngine<'a, P>,
    work: W,
}

impl<'a, W: Work, P: Placement> Ready<'a, W, P> {
    /// Start the work's command alone, after every store before this call:
    /// what a write-back writes is what its caller stored.
    ///
    /// # Errors
    ///
    /// The hardware did not take the start: the engine with its work, given
    /// back.
    pub fn start(mut self) -> Result<Running<'a, W, P>, Self> {
        let lines = self.work.lines();
        let words = &mut *self.engine.words;
        words.modify_sync_map(|w| {
            w.set_sync_map(W::CACHES);
        });
        words.modify_sync_addr(|w| {
            w.set_sync_addr(lines.start);
        });
        words.modify_sync_size(|w| {
            w.set_sync_size(lines.size);
        });
        words.order(Fence::MemoryThenDevice);
        let started = match W::COMMAND {
            Command::WriteBack => words.start_sync_ctrl_writeback_ena(),
            Command::Invalidate => words.start_sync_ctrl_invalidate_ena(),
        };
        match started {
            Ok(()) => Ok(Running {
                engine: self.engine,
                work: self.work,
            }),
            Err(_) => Err(self),
        }
    }
}

/// The engine while its command runs. It keeps the work: one that is let go
/// before its end, by a wait that ran out, keeps its memory for good, since
/// the engine may still drop lines of it.
#[must_use = "a running command is awaited to its end"]
pub struct Running<'a, W: Work, P: Placement> {
    engine: SyncEngine<'a, P>,
    work: W,
}

impl<W: Work, P: Placement> Running<'_, W, P> {
    /// The command's end: the work, given back. Every access after it comes
    /// after the end.
    ///
    /// # Errors
    ///
    /// It runs: the running engine, given back.
    pub fn ended(self) -> Result<W, Self> {
        if self.engine.words.read_sync_ctrl().sync_done() {
            self.engine.words.order(Fence::All);
            Ok(self.work)
        } else {
            Err(self)
        }
    }
}
