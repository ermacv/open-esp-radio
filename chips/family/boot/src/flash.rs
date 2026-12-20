//! The boot's flash: a read through the SPI1 user command port, and the
//! flash clock's timing sweep.
//!
//! **Read.** The boot reads flash itself, with the read command the ROM's
//! `esp_rom_spiflash_read` picks for the controller's read mode (the mode
//! the bootloader configured): the user command, address and dummy phases
//! of that command, once no command of the command word runs, then for
//! each chunk of at most [`CHUNK_WORDS`] words
//! the address and the input length, the user command started once none
//! runs, its completion waited for, and the data words copied out. A read
//! outside the flash, or one whose address is not word aligned, is refused
//! before any register is written. The boot programs and erases nothing.
//!
//! SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
//! a52ad751...ab87), Blobray function records of `_esp_rom_spiflash_read`
//! @0x2f80f0c2 (the read mode decoded from `CTRL`, `USER` and `USER2` set),
//! `esp_rom_spi_set_rd_cmd_bit_len` @0x2f80e020 (`USER1`, the address and
//! dummy phases) and `SPI_read_data` @0x2f80e24a (`ADDR`, `MISO_DLEN`,
//! `CMD.USR`, the data words); ESP-IDF 4d80c1b2
//! `components/esp_hal_mspi/spi_flash_hal_common.inc:239-252` (one read:
//! address, input length, start, completion, data) and
//! `components/esp_hal_mspi/esp32s31/include/hal/spimem_flash_ll.h:394-412`
//! (the data words).
//!
//! **Take.** Before any owner sets up a PLL, the flash owner compares the
//! flash clock and the chip-select times with the ones it wants and,
//! where one differs, writes both under a suspended fetch ([`take`]): the
//! sweep then starts from one clock and one chip-select setting, whatever
//! stage ran before.
//!
//! **Timing sweep.** The flash clock moves to the sweep's rate, and each
//! candidate timing must read back what the boot read at the take's
//! clock: first a direct 128-byte prefix through the command port, then a
//! whole untouched XIP page through the cache. The candidate in the middle
//! of the longest run of at least three that pass both (the first on a
//! tie) is applied; the remaining pages must then read back through the
//! cache. Any failure restores every timing word and the clock under a
//! suspended fetch, then fails the boot: nothing falls back to the
//! take's clock. Where fetch cannot be suspended again, nothing is
//! restored and the boot fails as `RollbackUnsuspended`. Each XIP page is
//! read once, cold, because a rejected candidate can leave corrupted lines
//! in the cache.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:183-383` (the
//! sweep) and `esp-hal/src/flash/tuning.rs:6-53` (`page_count`,
//! `select_window`, ported here).

use oer_portable_clock::Clock;

use crate::{
    Access, BootFailure, Busy,
    cache::{
        FetchSuspendRegisters, SuspendWaits, resume_fetch, suspend_fetch, with_fetch_suspended,
    },
    wait::{BootDeadline, BootWait},
};

/// The data words one user command reads at most: 64 bytes.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_mspi/include/hal/spi_flash_hal.h:28`
/// (`SPI_FLASH_HAL_MAX_READ_BYTES`) and
/// `components/soc/esp32s31/register/soc/spi1_mem_c_struct.h:1080` (`data_buf[16]`).
pub const CHUNK_WORDS: usize = 16;

/// The flash controller's read mode, as the bootloader configured it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashReadMode {
    Qio,
    Dio,
    Qout,
    Dout,
    FastRead,
    SlowRead,
}

/// What the boot knows of its flash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashGeometry {
    /// The flash's bytes.
    pub capacity: u32,
}

/// The SPI1 user command port's words a read uses.
pub trait FlashCommandRegisters {
    /// The read mode the controller is configured for.
    fn read_mode(&self, access: Access<'_>) -> FlashReadMode;
    /// Whether the controller sends continuous-mode bits from its status
    /// word; the boot's read sends them in the address phase instead.
    fn mode_bits_from_status(&self, access: Access<'_>) -> bool;
    /// Set the command, address and dummy phases of `mode`'s read command,
    /// which the chip's port holds, with an input phase and no output phase.
    fn configure_read(&mut self, access: Access<'_>, mode: FlashReadMode);
    /// Set the next command's address and its input of `last + 1` words.
    fn set_transfer(
        &mut self,
        access: Access<'_>,
        address: u32,
        last: oer_portable_bounded::Index<CHUNK_WORDS>,
    );
    /// Start the user command, or [`Busy`] while one runs.
    fn start(&mut self, access: Access<'_>) -> Result<(), Busy>;
    /// Whether any command of the command word still runs: the user
    /// command or any other the word starts.
    fn busy(&self, access: Access<'_>) -> bool;
    /// The data words of the last command.
    fn data(&self, access: Access<'_>) -> [u32; CHUNK_WORDS];
}

/// Why a flash read or the flash timing was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashFailure {
    /// The read's address is not word aligned.
    Misaligned,
    /// The read reaches past the flash.
    OutsideFlash,
    /// The controller sends continuous-mode bits from its status word.
    StatusModeBits,
    /// The tuning region is misaligned, too small or outside the flash, or
    /// the candidates are none or more than sixteen.
    TuningRegion,
    /// The scratch is shorter than the tuning region's pages.
    ScratchTooSmall,
    /// The bootstrap's exclusive tuning scratch was already claimed.
    ScratchClaimed,
    /// A cached read names a word outside the supplied XIP reference.
    XipOutside { index: usize, words: usize },
    /// No run of three candidates passed both reads.
    NoStableWindow,
    /// A page read back otherwise through the cache at the chosen timing.
    CacheMismatch,
    /// The sweep failed and fetch could not be suspended again to roll it
    /// back: the clock and the timing stay at the sweep's.
    RollbackUnsuspended,
}

impl FlashFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Misaligned => "flash-misaligned",
            Self::OutsideFlash => "flash-outside",
            Self::StatusModeBits => "flash-status-mode-bits",
            Self::TuningRegion => "flash-tuning-region",
            Self::ScratchTooSmall => "flash-tuning-scratch",
            Self::ScratchClaimed => "flash-tuning-scratch-claimed",
            Self::XipOutside { .. } => "flash-xip-outside",
            Self::NoStableWindow => "flash-no-stable-window",
            Self::CacheMismatch => "flash-cache-mismatch",
            Self::RollbackUnsuspended => "flash-rollback-unsuspended",
        }
    }
}

/// Read `destination.len()` words of flash from `address`, each user
/// command waited for with `wait` under `deadline`.
pub fn read<R, C>(
    registers: &mut R,
    flash: FlashGeometry,
    address: u32,
    destination: &mut [u32],
    wait: BootWait,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), BootFailure>
where
    R: FlashCommandRegisters,
    C: Clock + ?Sized,
{
    if !address.is_multiple_of(4) {
        return Err(FlashFailure::Misaligned.into());
    }
    let bytes = u32::try_from(destination.len())
        .ok()
        .and_then(|words| words.checked_mul(4))
        .ok_or(FlashFailure::OutsideFlash)?;
    if address
        .checked_add(bytes)
        .is_none_or(|end| end > flash.capacity)
    {
        return Err(FlashFailure::OutsideFlash.into());
    }
    if registers.mode_bits_from_status(Access::new()) {
        return Err(FlashFailure::StatusModeBits.into());
    }
    let mode = registers.read_mode(Access::new());
    // No phase of a running command changes: the whole command word is
    // idle before the read configures it.
    deadline.poll(wait, || (!registers.busy(Access::new())).then_some(()))?;
    registers.configure_read(Access::new(), mode);
    let mut chunk_address = address;
    let mut words = destination.iter_mut();
    // The loop runs while the chunk's last word is a word of a chunk: with
    // no word left the number wraps past every index, and the read ends.
    while let Ok(last) = oer_portable_bounded::Index::<CHUNK_WORDS>::new(
        words.len().min(CHUNK_WORDS).wrapping_sub(1),
    ) {
        // `last + 1` words of four bytes, at most `4 · CHUNK_WORDS`.
        let chunk_bytes = last.to_u32().wrapping_add(1).wrapping_mul(4);
        registers.set_transfer(Access::new(), chunk_address, last);
        deadline.poll(wait, || registers.start(Access::new()).ok())?;
        deadline.poll(wait, || (!registers.busy(Access::new())).then_some(()))?;
        let data = registers.data(Access::new());
        for (word, &read) in words.by_ref().take(CHUNK_WORDS).zip(&data) {
            *word = read;
        }
        chunk_address = chunk_address
            .checked_add(chunk_bytes)
            .ok_or(FlashFailure::OutsideFlash)?;
    }
    Ok(())
}

/// The flash clock's words the owner's take sets and the sweep moves and
/// restores.
pub trait FlashClockRegisters {
    /// The flash clock's source and divider.
    type Start: Copy + Eq;
    /// The clock the take wants: a source no PLL drives, so that the CPU
    /// clock's set-up does not reach the flash.
    const START: Self::Start;
    /// The clock as it reads now.
    fn start_clock(&self, access: Access<'_>) -> Self::Start;
    /// Write `start`.
    fn set_start_clock(&mut self, access: Access<'_>, start: Self::Start);
    /// The words as they read before the sweep.
    type Saved: Copy;
    /// Read the words.
    fn save_clock(&self, access: Access<'_>) -> Self::Saved;
    /// Move the flash clock to the sweep's rate.
    fn select_tuning_clock(&mut self, access: Access<'_>);
    /// Write the words back.
    fn restore_clock(&mut self, access: Access<'_>, saved: Self::Saved);
}

/// The controllers' input timing words, and the cache's controller's
/// chip-select times.
pub trait FlashTimingRegisters {
    /// The cache's controller's chip-select setup and hold.
    type ChipSelect: Copy + Eq;
    /// The chip-select times the take wants.
    const START_CHIP_SELECT: Self::ChipSelect;
    /// The chip-select times as they read now.
    fn chip_select(&self, access: Access<'_>) -> Self::ChipSelect;
    /// Write `times`.
    fn set_chip_select(&mut self, access: Access<'_>, times: Self::ChipSelect);
    /// One candidate timing.
    type Timing: Copy;
    /// The words as they read before the sweep.
    type Saved: Copy;
    /// Read the words.
    fn save_timing(&self, access: Access<'_>) -> Self::Saved;
    /// Move the controllers to the sweep's clock (dummy input on the
    /// controller's clock).
    fn select_tuning_input(&mut self, access: Access<'_>);
    /// Apply `timing` to the command port, and to the cache's reads too
    /// when `cache` is set, and latch it.
    fn apply_timing(&mut self, access: Access<'_>, timing: Self::Timing, cache: bool);
    /// Write the words back and latch them.
    fn restore_timing(&mut self, access: Access<'_>, saved: Self::Saved);
}

/// What the flash owner found at its take and did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashStart {
    /// The clock and the chip-select times were the wanted ones: nothing
    /// was written.
    Kept,
    /// A word differed: the one set-up wrote both.
    SetUp,
}

impl FlashStart {
    /// The word of the boot line.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::SetUp => "set-up",
        }
    }
}

/// The owners the flash owner's take reaches.
pub struct StartOwners<'a, F, K, S> {
    pub flash: &'a mut F,
    pub clock: &'a mut K,
    pub cache: &'a mut S,
}

/// Take the flash controllers as an earlier stage left them running, with
/// the cache fetching this image's code through them.
///
/// The take compares the flash clock and the chip-select times with the
/// wanted ones, [`FlashClockRegisters::START`] and
/// [`FlashTimingRegisters::START_CHIP_SELECT`]. Equal, it writes nothing.
/// Different, it writes both under a suspended instruction fetch, whichever
/// differed. The controllers are not reset: the cache fetches through them,
/// and a reset would drop the read mode and the timing an earlier stage
/// set (the read mode is read as found by [`read`]).
///
/// The caller runs from internal SRAM, before any owner sets up a PLL the
/// flash clock may come from.
pub fn take<F, K, S, C>(
    owners: StartOwners<'_, F, K, S>,
    waits: SuspendWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashStart, BootFailure>
where
    F: FlashTimingRegisters,
    K: FlashClockRegisters,
    S: FetchSuspendRegisters,
    C: Clock + ?Sized,
{
    let StartOwners {
        flash,
        clock,
        cache,
    } = owners;
    if clock.start_clock(Access::new()) == K::START
        && flash.chip_select(Access::new()) == F::START_CHIP_SELECT
    {
        return Ok(FlashStart::Kept);
    }
    with_fetch_suspended(cache, waits, deadline, || {
        clock.set_start_clock(Access::new(), K::START);
        flash.set_chip_select(Access::new(), F::START_CHIP_SELECT);
    })?;
    Ok(FlashStart::SetUp)
}

/// The tuning region's mapping, read through the cache.
pub trait XipWindow {
    /// Word `index` of the region's mapping, or the observed region bounds.
    fn word(&self, index: usize) -> Result<u32, FlashFailure>;
}

/// The flash pages the sweep compares, mapped for instruction fetch at
/// `virtual_start`; nothing else reads them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TuningRegion {
    pub physical_start: u32,
    pub virtual_start: u32,
    pub bytes: u32,
}

/// A page of the sweep.
pub const TUNING_PAGE_BYTES: u32 = 4096;
const TUNING_PAGE_WORDS: usize = TUNING_PAGE_BYTES as usize / core::mem::size_of::<u32>();
/// The most pages the sweep compares.
pub const TUNING_MAX_PAGES: usize = 31;
/// The scratch words the sweep needs for its most pages.
pub const TUNING_SCRATCH_WORDS: usize = TUNING_MAX_PAGES * TUNING_PAGE_WORDS;
/// The direct reference's words: a 128-byte prefix at flash address 0.
const PREFIX_WORDS: usize = 32;

/// The sweep's result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashTiming {
    /// The applied candidate.
    pub index: u8,
    /// One bit per candidate that passed the direct read.
    pub direct_mask: u16,
    /// One bit per candidate that also passed the cached read.
    pub cache_mask: u16,
}

/// The named waits of the sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TuningWaits {
    /// One user command.
    pub command: BootWait,
    /// The fetch suspension around the direct reads.
    pub suspend: SuspendWaits,
}

/// The pages of `region` the sweep compares: whole 4-KiB pages, at most
/// [`TUNING_MAX_PAGES`], at least one per candidate and three more, inside
/// the flash and the address space.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:6-23`.
pub const fn page_count(region: TuningRegion, capacity: u32, candidates: usize) -> Option<usize> {
    if candidates == 0
        || candidates > u16::BITS as usize
        || !region.physical_start.is_multiple_of(TUNING_PAGE_BYTES)
        || !region.virtual_start.is_multiple_of(TUNING_PAGE_BYTES)
    {
        return None;
    }
    let mut pages = (region.bytes / TUNING_PAGE_BYTES) as usize;
    if pages > TUNING_MAX_PAGES {
        pages = TUNING_MAX_PAGES;
    }
    let Some(bytes) = (pages as u32).checked_mul(TUNING_PAGE_BYTES) else {
        return None;
    };
    let Some(minimum_pages) = candidates.checked_add(3) else {
        return None;
    };
    if pages < minimum_pages {
        return None;
    }
    match region.physical_start.checked_add(bytes) {
        Some(end) if end <= capacity => {}
        _ => return None,
    }
    if region.virtual_start.checked_add(bytes).is_none() {
        return None;
    }
    Some(pages)
}

/// The middle of the longest run of at least three set bits among the low
/// `candidates` bits of `mask`; a tie keeps the first run.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:25-53`.
pub const fn select_window(mask: u16, candidates: usize) -> Option<usize> {
    let mut longest_start = 0;
    let mut longest_len = 0;
    let mut current_start = 0;
    let mut current_len = 0_usize;
    let mut candidate = 0;
    while candidate < candidates && candidate < u16::BITS as usize {
        if mask & (1 << candidate) != 0 {
            if current_len == 0 {
                current_start = candidate;
            }
            let Some(len) = current_len.checked_add(1) else {
                return None;
            };
            current_len = len;
            if current_len > longest_len {
                longest_start = current_start;
                longest_len = current_len;
            }
        } else {
            current_len = 0;
        }
        let Some(next) = candidate.checked_add(1) else {
            return None;
        };
        candidate = next;
    }
    if longest_len >= 3 {
        longest_start.checked_add(longest_len / 2)
    } else {
        None
    }
}

/// The owners the sweep moves: the command port and timing words, the
/// flash clock and the instruction-fetch suspension, and the tuning
/// region's mapping it reads.
pub struct TuningOwners<'a, F, K, S, X> {
    pub flash: &'a mut F,
    pub clock: &'a mut K,
    pub cache: &'a mut S,
    pub xip: &'a X,
}

/// Sweep `timings` at the flash clock's tuning rate and apply the chosen
/// one, comparing against `region` read into `scratch` first.
///
/// The caller runs from internal SRAM with interrupts masked and the
/// branch predictor off: instruction fetch from flash is suspended while
/// the timing changes.
pub fn tune<F, K, S, X, C>(
    owners: TuningOwners<'_, F, K, S, X>,
    flash: FlashGeometry,
    region: TuningRegion,
    timings: &[F::Timing],
    scratch: &mut [u32],
    waits: TuningWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashTiming, BootFailure>
where
    F: FlashCommandRegisters + FlashTimingRegisters,
    K: FlashClockRegisters,
    S: FetchSuspendRegisters,
    X: XipWindow,
    C: Clock + ?Sized,
{
    let TuningOwners {
        flash: port,
        clock,
        cache,
        xip,
    } = owners;
    let candidates = timings.len();
    if candidates == 0 || candidates > u16::BITS as usize {
        return Err(FlashFailure::TuningRegion.into());
    }
    let pages = page_count(region, flash.capacity, candidates).ok_or(FlashFailure::TuningRegion)?;
    let reference_words = pages
        .checked_mul(TUNING_PAGE_WORDS)
        .ok_or(FlashFailure::TuningRegion)?;
    let verification_pages = pages
        .checked_sub(candidates)
        .ok_or(FlashFailure::TuningRegion)?;
    let Some(scratch) = scratch.get_mut(..reference_words) else {
        return Err(FlashFailure::ScratchTooSmall.into());
    };
    let mut prefix = [0_u32; PREFIX_WORDS];
    read(port, flash, 0, &mut prefix, waits.command, deadline)?;
    let mut remaining = &mut *scratch;
    let mut address = region.physical_start;
    for _ in 0..pages {
        let (words, rest) = remaining
            .split_first_chunk_mut::<TUNING_PAGE_WORDS>()
            .ok_or(FlashFailure::ScratchTooSmall)?;
        read(port, flash, address, words, waits.command, deadline)?;
        address = address
            .checked_add(TUNING_PAGE_BYTES)
            .ok_or(FlashFailure::TuningRegion)?;
        remaining = rest;
    }

    let saved_clock = clock.save_clock(Access::new());
    let saved_timing = port.save_timing(Access::new());
    let mut suspended = Some(suspend_fetch(cache, waits.suspend, deadline)?);
    clock.select_tuning_clock(Access::new());
    port.select_tuning_input(Access::new());

    let swept = sweep(
        port,
        cache,
        xip,
        flash,
        timings,
        &prefix,
        scratch,
        verification_pages,
        &mut suspended,
        waits,
        deadline,
    );
    // The clock and the timing words change only while fetch is
    // suspended: where the suspension cannot be had again (a failed one
    // undid itself and left fetch running), they stay at the sweep's and
    // the boot fails with `RollbackUnsuspended`.
    let rollback = |port: &mut F,
                    clock: &mut K,
                    cache: &mut S,
                    suspended: Option<_>|
     -> Result<(), BootFailure> {
        let suspended = match suspended {
            Some(held) => held,
            None => suspend_fetch(cache, waits.suspend, deadline)
                .map_err(|_| FlashFailure::RollbackUnsuspended)?,
        };
        clock.restore_clock(Access::new(), saved_clock);
        port.restore_timing(Access::new(), saved_timing);
        resume_fetch(cache, suspended);
        Ok(())
    };
    let timing = match swept {
        Ok(timing) => timing,
        Err(failure) => {
            rollback(port, clock, cache, suspended.take())?;
            return Err(failure);
        }
    };
    if let Some(suspended) = suspended.take() {
        resume_fetch(cache, suspended);
    }
    // The pages no candidate read, through the cache at the chosen timing.
    for page in 0..verification_pages {
        let failure = match page_matches(xip, scratch, page) {
            Ok(true) => continue,
            Ok(false) => FlashFailure::CacheMismatch.into(),
            Err(failure) => failure,
        };
        rollback(port, clock, cache, None)?;
        return Err(failure);
    }
    Ok(timing)
}

/// The candidates' reads, fetch suspended on entry; on return `suspended`
/// holds the suspension if one is in force.
#[expect(
    clippy::too_many_arguments,
    reason = "one sweep over the owners, the references and its waits"
)]
fn sweep<F, S, X, C>(
    port: &mut F,
    cache: &mut S,
    xip: &X,
    flash: FlashGeometry,
    timings: &[F::Timing],
    prefix: &[u32; PREFIX_WORDS],
    scratch: &[u32],
    verification_pages: usize,
    suspended: &mut Option<crate::cache::SuspendedFetch>,
    waits: TuningWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashTiming, BootFailure>
where
    F: FlashCommandRegisters + FlashTimingRegisters,
    S: FetchSuspendRegisters,
    X: XipWindow,
    C: Clock + ?Sized,
{
    let mut direct_mask = 0_u16;
    let candidates = timings
        .iter()
        .zip(core::iter::successors(Some(1_u16), |bit| {
            bit.checked_mul(2)
        }));
    for (&timing, bit) in candidates.clone() {
        port.apply_timing(Access::new(), timing, false);
        let mut received = [0_u32; PREFIX_WORDS];
        read(port, flash, 0, &mut received, waits.command, deadline)?;
        if received == *prefix {
            direct_mask |= bit;
        }
    }
    // Each candidate reads its own untouched page, so no cache hit passes
    // it falsely.
    let mut cache_mask = 0_u16;
    for (candidate, (&timing, bit)) in candidates.enumerate() {
        if direct_mask & bit == 0 {
            continue;
        }
        port.apply_timing(Access::new(), timing, true);
        if let Some(held) = suspended.take() {
            resume_fetch(cache, held);
        }
        let page = verification_pages
            .checked_add(candidate)
            .ok_or(FlashFailure::TuningRegion)?;
        if page_matches(xip, scratch, page)? {
            cache_mask |= bit;
        }
        *suspended = Some(suspend_fetch(cache, waits.suspend, deadline)?);
    }
    let usable = direct_mask & cache_mask;
    let best = select_window(usable, timings.len()).ok_or(FlashFailure::NoStableWindow)?;
    let chosen = timings
        .get(best)
        .copied()
        .ok_or(FlashFailure::NoStableWindow)?;
    port.apply_timing(Access::new(), chosen, true);
    Ok(FlashTiming {
        // At most sixteen candidates.
        index: best as u8,
        direct_mask,
        cache_mask,
    })
}

fn page_matches<X: XipWindow>(xip: &X, scratch: &[u32], page: usize) -> Result<bool, BootFailure> {
    let start = page
        .checked_mul(TUNING_PAGE_WORDS)
        .ok_or(FlashFailure::TuningRegion)?;
    let end = start
        .checked_add(TUNING_PAGE_WORDS)
        .ok_or(FlashFailure::TuningRegion)?;
    let words = scratch
        .get(start..end)
        .ok_or(FlashFailure::ScratchTooSmall)?;
    for (index, &word) in (start..end).zip(words) {
        if xip.word(index)? != word {
            return Ok(false);
        }
    }
    Ok(true)
}
