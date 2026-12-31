#![no_std]
#![forbid(unsafe_code)]

//! The L1 caches' driver at boot, over the caches' block
//! (`oer-ip-espressif-cache-block`): the order of its operations and
//! their waits, each a named boot wait under the boot's deadline.
//!
//! - **The take** ([`take`]): the caches' clocks are held open, the vendor's
//!   first step, and each cache's arbitration is written ([`ARBITRATION`],
//!   [`INSTRUCTION_ARBITRATION`]), whatever the loader left. Autoload off is the
//!   known state of the three caches, compared once; one that is on is turned off in all three.
//!   **It stays off while a program runs**: over code in the PSRAM an instruction cache that loads ahead under
//!   [`INSTRUCTION_ARBITRATION`] ends its hart in an instruction access fault, and under the other arbitration
//!   it makes the program slower (HW_S31_ICACHE_AUTOLOAD_ARBITRATION_20261230).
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
//! - **A work of the sync engine** ([`sync`]): what the engine is asked to do
//!   ([`Work`]), awaited to its end and given back. A wait that ran out gives it back too, or the
//!   engine that still has it ([`NotDone`]), which [`finish`] awaits further.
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

use oer_ip_espressif_cache_block::{
    Autoload, DropInstructions, Ready, Running, SyncEngine, Work, WriteBack,
};
pub use oer_ip_espressif_cache_block::{
    CORE_0, CORE_1, CacheArbitration, InstructionCache, Lines, LinesRefused, Suspended,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, Duration};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{CacheClock, CachesPlaced};
use oer_soc_espressif_family_boot::{
    WaitFailure,
    wait::{BootDeadline, BootWait},
};

#[cfg(test)]
mod tests;

/// The L1 caches' device, at the chip's place of it unless a test gives another.
pub type L1Cache<P = CachesPlaced> = oer_ip_espressif_cache_block::L1Cache<P>;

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

/// How the data cache picks among the buses that wait for it, in every image: at random, as
/// the vendor's loader sets it, written here whoever loaded the image.
///
/// It departs from the vendor's word of November 2026, which names round robin with the bus
/// held ([`CacheArbitration::HoldUntilFetched`]) as the default to come: in every other mode a
/// hart that loads one cacheable address again and again may keep the other hart's miss
/// waiting for good. No hart of ours does so: none polls a word of cached memory, which the
/// image check `polls` holds. The one case that does it on purpose,
/// `misses-beside-a-polling-hart` of `hart-1`, was served in both modes. The held bus would
/// cost two harts that miss at once a quarter of their speed, 19 rounds over the PSRAM for 25,
/// and pull their supply further down.
///
/// SOURCE(esp32s31): ESP_IDF_4D80C1B2_S31_CACHE_ARBITRATION (the modes, and the loader's
/// write), ESP_IDF_ISSUE_19369_DCACHE_ARBITRATION (the vendor's word on them),
/// HW_S31_DCACHE_ARBITRATION_20261224 and HW_S31_DCACHE_ARBITRATION_PSRAM_POLL_20261224 (0
/// and 2 beside a hart that polls: both served it),
/// HW_S31_DCACHE_ARBITRATION_PRICE_20261224 (what each mode costs one hart and two).
pub const ARBITRATION: CacheArbitration = CacheArbitration::Random;

/// How each instruction cache picks, in every image: at random, as the vendor's
/// loader sets it. Each serves one hart, and so nobody but its own autoload can keep that hart's fetch
/// waiting: with it on, a fetch waits past its bus's limit and faults. **So this value stands only with
/// the autoload off**, as [`take`] leaves it.
///
/// SOURCE(esp32s31): ESP_IDF_4D80C1B2_S31_CACHE_ARBITRATION,
/// HW_S31_ICACHE_AUTOLOAD_ARBITRATION_20261230 and HW_S31_ICACHE_AUTOLOAD_FAULTS_20261229 (one hart and two),
/// HW_S31_WORDS_AT_BOOT_20261224 (what the loader leaves, and the ROM not).
pub const INSTRUCTION_ARBITRATION: CacheArbitration = CacheArbitration::Random;

/// How the caches were found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CachesStart {
    /// No cache loaded ahead.
    Kept,
    /// Autoload was on in at least one: it was turned off in all three.
    AutoloadStopped,
}

/// Take the caches: their clocks held open by `clock`, their word of the clocks'
/// block; the arbitration by [`INSTRUCTION_ARBITRATION`] and [`ARBITRATION`]; and
/// autoload off in all three. The clocks come first, as in the vendor's
/// `cache_hal_init`, whose loader set the same values before us: written here,
/// they are ours whoever loaded the image.
///
/// One word of the caches stays as the ROM leaves it, for the ROM runs at every
/// start: `L1_CACHE_ACS_FAIL_CTRL`, by which a failed access of a cache reaches
/// the bus that asked (ROM_REV0_BOOT_CACHE_ACCESS_FAIL).
///
/// Two more stand as the reset leaves them. The early restart is on: a hart goes on once its
/// word has come, and `L1_CACHE_MISS_ACCESS_CTRL` would only disable it, for 9 cycles more a line of
/// code and up to 36 a line of data (HW_S31_CACHE_LINE_COSTS_20261230). The critical word first is
/// off: with `L1_CACHE_WRAP_AROUND_CTRL` a program in the PSRAM faults
/// (HW_S31_CACHE_WORD_FIRST_FAULTS_20261230).
pub fn take<P: Placement, K: Placement>(
    cache: &mut L1Cache<P>,
    clock: &mut CacheClock<K>,
) -> CachesStart {
    clock.hold_open();
    cache.arbitrate_instructions(INSTRUCTION_ARBITRATION);
    cache.arbitrate(ARBITRATION);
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
pub fn suspend<'a, const CORE: usize, P: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    cache: InstructionCache<'a, CORE, P>,
    waits: &SuspendWaits,
    deadline: &BootDeadline<'_, C, D>,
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

/// A work that was not done within its wait. Nothing of it is lost: who drops this value drops
/// what it holds.
#[must_use = "it holds the work, and with it the memory that was given up"]
pub struct NotDone<'a, W: Work, P: Placement> {
    /// The wait that ran out.
    pub failure: WaitFailure,
    /// Where the work is.
    pub work: Left<'a, W, P>,
}

/// Where a work is whose wait ran out.
pub enum Left<'a, W: Work, P: Placement> {
    /// The engine never took it, for it was busy or refused the start: it is its asker's again,
    /// and nothing of it is done.
    NotStarted(W),
    /// The engine has it and may be at it still. [`finish`] waits on; no other work starts
    /// while this value lives.
    ///
    /// No write is known that stops the engine. One that never ends is a peripheral that no stop
    /// takes down.
    Running(Running<'a, W, P>),
}

impl<W: Work, P: Placement> core::fmt::Debug for NotDone<'_, W, P> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let left = match &self.work {
            Left::NotStarted(_) => "not started",
            Left::Running(_) => "running",
        };
        formatter
            .debug_struct("NotDone")
            .field("failure", &self.failure)
            .field("work", &left)
            .finish()
    }
}

/// Do `work` with the caches' sync engine and give it back: each of its
/// three polls (the engine idle, its start taken, its end) by `wait`.
///
/// # Errors
///
/// The wait that ran out, with the work or with the engine that has it ([`NotDone`]).
pub fn sync<'a, W: Work, P: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    engine: SyncEngine<'a, P>,
    work: W,
    wait: BootWait,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<W, NotDone<'a, W, P>> {
    let not_started = |failure, work| NotDone {
        failure,
        work: Left::NotStarted(work),
    };
    let idle = match deadline.carry(wait, engine, SyncEngine::idle) {
        Ok(idle) => idle,
        Err(failure) => return Err(not_started(failure, work)),
    };
    match deadline.carry_or_return(wait, idle.over(work), Ready::start) {
        Ok(running) => finish(running, wait, deadline),
        Err((failure, ready)) => Err(not_started(failure, ready.into_work())),
    }
}

/// Await the end of a work that the engine has, by `wait`, and give it back.
///
/// # Errors
///
/// The wait that ran out, with the engine as it is: it can be awaited again.
pub fn finish<'a, W: Work, P: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    running: Running<'a, W, P>,
    wait: BootWait,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<W, NotDone<'a, W, P>> {
    deadline
        .carry_or_return(wait, running, Running::ended)
        .map_err(|(failure, running)| NotDone {
            failure,
            work: Left::Running(running),
        })
}

/// Publish `lines` to instruction fetch, each command's start and end
/// awaited by `wait`.
///
/// # Errors
///
/// The wait that ran out: no command follows it.
pub fn publish<P: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    cache: &mut L1Cache<P>,
    lines: Lines,
    wait: BootWait,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<(), WaitFailure> {
    // The three works are of lines alone and hold no memory: what is left of one that was not done
    // is let go.
    let mut each =
        |work| sync(cache.sync_engine(), work, wait, deadline).map_err(|not_done| not_done.failure);
    let WriteBack(lines) = each(WriteBack(lines)).and_then(each)?;
    sync(cache.sync_engine(), DropInstructions(lines), wait, deadline)
        .map(drop)
        .map_err(|not_done| not_done.failure)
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
pub fn open_second_core<P: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    cache: &mut L1Cache<P>,
    waits: &SuspendWaits,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<(), WaitFailure> {
    suspend(cache.instruction_cache::<CORE_1>(), waits, deadline).map(drop)
}
