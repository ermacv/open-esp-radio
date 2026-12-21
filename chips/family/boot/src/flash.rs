//! The boot's flash: a read through the SPI1 user command port, and the
//! flash clock's timing sweep.
//!
//! **Read.** The boot reads flash itself over the flash's command port,
//! whose block the flash owner lends ([`FlashPort`]) and the chip's driver
//! reads through ([`FlashReader`], an `oer-portable-command-port` port):
//! for each chunk of at most [`INPUT_WORDS`] words, one transaction of the
//! boot's read ([`FlashReader::read`], the read of the mode the ROM reads
//! the first image in, chosen at compile time), run to its end under one
//! wait, and its data words copied out. A read outside the flash, or one whose
//! address is not word aligned, is refused before any register is
//! written. The boot programs and erases nothing.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hal_mspi/spi_flash_hal_common.inc:239-252` (one read:
//! address, input length, start, completion, data).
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

use oer_portable_bounded::Index;
use oer_portable_clock::Clock;
use oer_portable_command_port::{CommandPort, INPUT_WORDS, Input, Transaction};

use crate::{
    Access, BootFailure,
    cache::{
        FetchSuspendRegisters, SuspendWaits, resume_fetch, suspend_fetch, with_fetch_suspended,
    },
    wait::{BootDeadline, BootWait, WaitFailure},
};

/// What the boot knows of its flash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashGeometry {
    /// The flash's bytes.
    pub capacity: u32,
}

/// The flash owner's command port: the block it lends a read.
pub trait FlashPort {
    /// The command port's block.
    type Block;
    /// The block, lent for one read.
    fn command_port(&mut self, access: Access<'_>) -> &mut Self::Block;
}

/// The chip's flash reader: the driver that joins the flash to its
/// command port's block, wired where the chip's facts say.
pub trait FlashReader {
    /// The command port's block it reads through.
    type Block;
    /// The mode of the boot's read.
    type Mode;
    /// The block under a deadline: each transaction's polls run under its
    /// wait, each from its own start.
    type Port<'a, C: Clock + ?Sized + 'a>: CommandPort<Mode = Self::Mode, Wait = BootWait, Exhausted = WaitFailure>
    where
        Self: 'a,
        Self::Block: 'a;
    /// The port over `block`, its polls under `deadline`.
    fn port<'a, C: Clock + ?Sized>(
        block: &'a mut Self::Block,
        deadline: &'a BootDeadline<'a, C>,
    ) -> Self::Port<'a, C>;
    /// The boot's read of `last_bit + 1` bits from `address`: the flash's
    /// read in the mode the chip's ROM reads the first image in, which
    /// the stages after it keep (a fact of the chip, at compile time).
    fn read(address: u32, last_bit: Index<{ INPUT_WORDS * 32 }>) -> Transaction<Self::Mode>;
    /// Whether `block` sends continuous-mode bits from its status word, as
    /// an earlier stage left it; the boot's read sends them in the address
    /// phase instead.
    fn status_sends_mode_bits(block: &Self::Block) -> bool;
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

/// Read `destination.len()` words of flash from `address` through
/// `owner`'s command port, by `R`, each transaction run under `wait`
/// within `deadline`.
pub fn read<R, F, C>(
    owner: &mut F,
    flash: FlashGeometry,
    address: u32,
    destination: &mut [u32],
    wait: BootWait,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), BootFailure>
where
    R: FlashReader,
    F: FlashPort<Block = R::Block>,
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
    let block = owner.command_port(Access::new());
    if R::status_sends_mode_bits(block) {
        return Err(FlashFailure::StatusModeBits.into());
    }
    let mut port = R::port(block, deadline);
    let mut chunk_address = address;
    let mut words = destination.iter_mut();
    // The loop runs while the chunk's last word is a word of a chunk: with
    // no word left the number wraps past every index, and the read ends.
    while let Ok(last) = Index::<INPUT_WORDS>::new(words.len().min(INPUT_WORDS).wrapping_sub(1)) {
        // `last + 1` words of four bytes, at most `4 · INPUT_WORDS`.
        let chunk_bytes = last.to_u32().wrapping_add(1).wrapping_mul(4);
        // `32 · last + 31` bits less one, at most `32 · INPUT_WORDS − 1`,
        // the bound's last index: the clamp never clamps.
        let last_bit = Index::clamped(last.get().wrapping_mul(32).wrapping_add(31));
        let ended = port.transact(&R::read(chunk_address, last_bit), wait)?;
        for (word, index) in words.by_ref().take(INPUT_WORDS).zip(Index::every()) {
            *word = ended.word(index);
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
/// and a reset would drop the cache side's read mode and the timing an
/// earlier stage set.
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
pub fn tune<R, F, K, S, X, C>(
    owners: TuningOwners<'_, F, K, S, X>,
    flash: FlashGeometry,
    region: TuningRegion,
    timings: &[F::Timing],
    scratch: &mut [u32],
    waits: TuningWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashTiming, BootFailure>
where
    R: FlashReader,
    F: FlashPort<Block = R::Block> + FlashTimingRegisters,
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
    read::<R, _, _>(port, flash, 0, &mut prefix, waits.command, deadline)?;
    let mut remaining = &mut *scratch;
    let mut address = region.physical_start;
    for _ in 0..pages {
        let (words, rest) = remaining
            .split_first_chunk_mut::<TUNING_PAGE_WORDS>()
            .ok_or(FlashFailure::ScratchTooSmall)?;
        read::<R, _, _>(port, flash, address, words, waits.command, deadline)?;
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

    let swept = sweep::<R, _, _, _, _>(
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
fn sweep<R, F, S, X, C>(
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
    R: FlashReader,
    F: FlashPort<Block = R::Block> + FlashTimingRegisters,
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
        read::<R, _, _>(port, flash, 0, &mut received, waits.command, deadline)?;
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
