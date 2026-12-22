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

//! The L1 caches (`CACHE`): the device [`L1Cache`] over the PAC's
//! `CacheBoot` part. Core 0's and core 1's instruction caches and the one
//! data cache share its words, so it is their one writer and lends what a
//! caller needs of them:
//!
//! - **Autoload** ([`L1Cache::autoload`], [`L1Cache::stop_autoload`]): the
//!   loads each of the three caches makes ahead of its core's.
//! - **A core's instruction fetch suspended**
//!   ([`InstructionCache::shut`]): the core's instruction bus shut, by a
//!   guard whose end opens it. Its states follow the ROM's suspension, each poll
//!   giving the next state or the same one back: [`Shut`], the loads and
//!   the engines awaited ([`AutoloadEnded`], [`PreloadEnded`],
//!   [`SyncIdle`]), [`Quiet`], the cache frozen and thawed ([`Freezing`],
//!   [`Frozen`], [`Thawing`]) and [`Suspended`]. The freeze is a guard
//!   inside the bus's: its end thaws the cache.
//! - **The sync engine** ([`L1Cache::sync_engine`]): one command over whole
//!   lines ([`Lines`]) at a time, [`SyncEngine::idle`], [`Idle::start`],
//!   [`Running::ended`], and the proof of its end, [`Synced`].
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

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
/// The model's name of an instruction bus's access to its cache.
pub use oer_soc_espressif_esp32s31_pac::cache::dictionaries::IbusAccess;
use oer_soc_espressif_esp32s31_pac::{
    cache::{CacheBoot, LINE_BYTES},
    dictionaries::{L1Cache as Cache, L1CacheMap},
    instances,
};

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

/// The caches a sync command acts on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Caches {
    /// The data cache.
    Data,
    /// Both cores' instruction caches.
    Instruction,
}

impl Caches {
    const fn map(self) -> L1CacheMap {
        match self {
            Self::Data => L1CacheMap::EMPTY.with(Cache::Data),
            Self::Instruction => L1CacheMap::EMPTY
                .with(Cache::Instruction0)
                .with(Cache::Instruction1),
        }
    }
}

/// One command of the sync engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    /// Write the range's dirty lines back to memory.
    Writeback,
    /// Drop the range's lines.
    Invalidate,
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

/// The engine while no command runs: its range may be written.
#[must_use = "an idle engine starts nothing until it is started"]
pub struct Idle<'a, P: Placement>(SyncEngine<'a, P>);

impl<'a, P: Placement> Idle<'a, P> {
    /// Start `command` alone on `caches` over `lines`.
    ///
    /// # Errors
    ///
    /// The hardware did not take the start: the idle engine, given back.
    pub fn start(
        self,
        command: Command,
        caches: Caches,
        lines: Lines,
    ) -> Result<Running<'a, P>, Self> {
        let words = &mut *self.0.words;
        words.modify_sync_map(|w| {
            w.set_sync_map(caches.map());
        });
        words.modify_sync_addr(|w| {
            w.set_sync_addr(lines.start);
        });
        words.modify_sync_size(|w| {
            w.set_sync_size(lines.size);
        });
        let started = match command {
            Command::Writeback => words.start_sync_ctrl_writeback_ena(),
            Command::Invalidate => words.start_sync_ctrl_invalidate_ena(),
        };
        match started {
            Ok(()) => Ok(Running {
                engine: self.0,
                synced: Synced {
                    command,
                    caches,
                    lines,
                },
            }),
            Err(_) => Err(self),
        }
    }
}

/// The engine while its command runs.
#[must_use = "a running command is awaited to its end"]
pub struct Running<'a, P: Placement> {
    engine: SyncEngine<'a, P>,
    /// What the command's end proves.
    synced: Synced,
}

impl<P: Placement> Running<'_, P> {
    /// The command's end.
    ///
    /// # Errors
    ///
    /// It runs: the running engine, given back.
    pub fn ended(self) -> Result<Synced, Self> {
        if self.engine.words.read_sync_ctrl().sync_done() {
            Ok(self.synced)
        } else {
            Err(self)
        }
    }
}

/// Proof that a command ended, over which caches and lines:
/// [`Running::ended`] alone gives it.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "what the command did is what its caller asked it for"]
pub struct Synced {
    command: Command,
    caches: Caches,
    lines: Lines,
}

impl Synced {
    /// The command that ended.
    pub const fn command(&self) -> Command {
        self.command
    }

    /// The caches it acted on.
    pub const fn caches(&self) -> Caches {
        self.caches
    }

    /// The lines it acted on.
    pub const fn lines(&self) -> Lines {
        self.lines
    }
}
