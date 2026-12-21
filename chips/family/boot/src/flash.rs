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
//! **Take.** Before any owner sets up a PLL, the chip's flash driver
//! ([`FlashDriver`]) compares the words of the flash's controllers with
//! its set-up, and the flash clock with the start's ([`take`]). Equal,
//! nothing is written. Controllers that differ are set up once, their
//! reset first; a clock that differs is written. Both happen under one
//! suspended fetch, so the sweep starts from one set-up and one clock,
//! whatever stage ran before. The set-up holds no input timing: one an
//! earlier stage left is a difference, and the sweep follows the take.
//!
//! The reset waits for the controllers: the driver closes their
//! interface to the cache and waits, by its name and its own bound, until
//! no transfer runs in them. A suspended fetch alone does not say so: it
//! drains one instruction cache, not the controllers' queues. A wait that
//! ends without them idle fails the boot with that wait's name: nothing
//! was reset, the interface is open again and fetch runs.
//!
//! **Timing sweep.** The flash clock moves to the sweep's rate, and each
//! candidate timing must read back what the boot read at the take's
//! clock: first a direct 128-byte prefix through the command port, then a
//! whole untouched XIP page through the cache. The candidate in the middle
//! of the longest run of at least three that pass both (the first on a
//! tie) is applied; the remaining pages must then read back through the
//! cache. Any failure sets the controllers up again, their reset first,
//! and writes the start's clock under a suspended fetch, then fails the
//! boot: nothing is kept from before the sweep to be written back, and
//! nothing falls back to the take's clock. Where fetch cannot be
//! suspended again, nothing is written and the boot fails as
//! `RollbackUnsuspended`; where the controllers do not come to rest,
//! their set-up and the clock stay at the sweep's and the boot fails with
//! that wait's name. Each XIP page is read once, cold, because a
//! rejected candidate can leave corrupted lines in the cache.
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
}

/// Why a flash read or the flash timing was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashFailure {
    /// The read's address is not word aligned.
    Misaligned,
    /// The read reaches past the flash.
    OutsideFlash,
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
    /// back: the clock and the controllers stay at the sweep's.
    RollbackUnsuspended,
}

impl FlashFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Misaligned => "flash-misaligned",
            Self::OutsideFlash => "flash-outside",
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
/// within `deadline`. The take ran before it: the controller sends no
/// continuous-mode bits from its status word, which the read sends in its
/// address phase.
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
    let mut port = R::port(owner.command_port(Access::new()), deadline);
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

/// What a compare of words with the ones wanted found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Words {
    /// Every word reads as wanted.
    Equal,
    /// A word reads otherwise.
    Differs,
}

impl Words {
    /// The word of the boot line for what the take did with what it
    /// found: equal words kept, others set up.
    pub const fn start(self) -> &'static str {
        match self {
            Self::Equal => "kept",
            Self::Differs => "set-up",
        }
    }
}

/// Whose reads a candidate timing is applied to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimedReads {
    /// The command port's alone.
    CommandPort,
    /// The command port's and the cache's.
    CommandPortAndCache,
}

/// The chip's flash driver, as the take and the sweep use it: the owner
/// of the flash's controllers, lent `Keeper`, the keeper of their clock
/// and of their reset.
pub trait FlashDriver<Keeper> {
    /// One candidate timing.
    type Timing: Copy;
    /// Whether every word of the controllers' set-up reads as the set-up
    /// writes it. It writes nothing.
    fn controllers(&self, access: Access<'_>) -> Words;
    /// The controllers' one set-up: their interface to the cache closed,
    /// `idle` awaited until no transfer runs in them, their reset, which
    /// `keeper` lends, each controller's words, and the interface opened
    /// last. The words hold no input timing.
    ///
    /// # Errors
    ///
    /// The controllers did not come to rest within `idle` or `deadline`:
    /// nothing was reset, no word of the set-up is written and the
    /// interface is open again.
    fn set_up_controllers<C: Clock + ?Sized>(
        &mut self,
        access: Access<'_>,
        keeper: &mut Keeper,
        idle: BootWait,
        deadline: &BootDeadline<'_, C>,
    ) -> Result<(), WaitFailure>;
    /// Whether the flash clock is the start's: a source no PLL drives, so
    /// that the CPU clock's set-up does not reach the flash. It writes
    /// nothing.
    fn start_clock(keeper: &Keeper, access: Access<'_>) -> Words;
    /// Write the start's flash clock.
    fn set_start_clock(keeper: &mut Keeper, access: Access<'_>);
    /// Move the flash clock, then the controllers, to the sweep's rate
    /// (dummy input on the controller's clock).
    fn select_tuning_clock(&mut self, access: Access<'_>, keeper: &mut Keeper);
    /// Apply `timing` to `reads`, and latch it.
    fn apply_timing(&mut self, access: Access<'_>, timing: Self::Timing, reads: TimedReads);
}

/// What the take found, and so did: the controllers and the flash clock,
/// each kept where its words were equal and set up where they differed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashStart {
    /// The controllers' set-up words.
    pub controllers: Words,
    /// The flash clock.
    pub clock: Words,
}

/// The owners the take reaches: the flash driver, the keeper it is lent
/// and the instruction-fetch suspension.
pub struct StartOwners<'a, F, K, S> {
    pub flash: &'a mut F,
    pub keeper: &'a mut K,
    pub cache: &'a mut S,
}

/// The named waits of a take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TakeWaits {
    /// The fetch suspension the set-up runs under.
    pub suspend: SuspendWaits,
    /// The controllers at rest before their reset: their interface closed
    /// and every transfer in them ended.
    pub idle: BootWait,
}

/// Take the flash controllers as an earlier stage left them running, with
/// the cache fetching this image's code through them.
///
/// The take compares the controllers' words with their set-up and the
/// flash clock with the start's. Equal, it writes nothing. Different, it
/// suspends instruction fetch once and, under it, sets the controllers up
/// (their reset first) where they differed and writes the clock where it
/// differed.
///
/// # Errors
///
/// The fetch did not suspend, or the controllers did not come to rest
/// before their reset, each by its wait's name. Then neither the
/// controllers' set-up nor the clock is written, and fetch runs.
///
/// The caller runs from internal SRAM, before any owner sets up a PLL the
/// flash clock may come from.
pub fn take<F, K, S, C>(
    owners: StartOwners<'_, F, K, S>,
    waits: TakeWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashStart, BootFailure>
where
    F: FlashDriver<K>,
    S: FetchSuspendRegisters,
    C: Clock + ?Sized,
{
    let StartOwners {
        flash,
        keeper,
        cache,
    } = owners;
    let start = FlashStart {
        controllers: flash.controllers(Access::new()),
        clock: F::start_clock(keeper, Access::new()),
    };
    if start.controllers == Words::Equal && start.clock == Words::Equal {
        return Ok(start);
    }
    with_fetch_suspended(cache, waits.suspend, deadline, || {
        if start.controllers == Words::Differs {
            flash.set_up_controllers(Access::new(), keeper, waits.idle, deadline)?;
        }
        if start.clock == Words::Differs {
            F::set_start_clock(keeper, Access::new());
        }
        Ok::<(), WaitFailure>(())
    })??;
    Ok(start)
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
    /// The take's: the fetch suspension, here around the direct reads,
    /// and the controllers at rest before the way back's reset.
    pub take: TakeWaits,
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

/// The owners the sweep moves: the flash driver, the keeper it is lent
/// and the instruction-fetch suspension, and the tuning region's mapping
/// it reads.
pub struct TuningOwners<'a, F, K, S, X> {
    pub flash: &'a mut F,
    pub keeper: &'a mut K,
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
    timings: &[<F as FlashDriver<K>>::Timing],
    scratch: &mut [u32],
    waits: TuningWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashTiming, BootFailure>
where
    R: FlashReader,
    F: FlashPort<Block = R::Block> + FlashDriver<K>,
    S: FetchSuspendRegisters,
    X: XipWindow,
    C: Clock + ?Sized,
{
    let TuningOwners {
        flash: port,
        keeper,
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

    let mut suspended = Some(suspend_fetch(cache, waits.take.suspend, deadline)?);
    port.select_tuning_clock(Access::new(), keeper);

    let swept = sweep::<R, _, K, _, _, _>(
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
    // The clock and the controllers' words change only while fetch is
    // suspended: where the suspension cannot be had again (a failed one
    // undid itself and left fetch running), they stay at the sweep's and
    // the boot fails with `RollbackUnsuspended`. The way back is the
    // take's one set-up, the controllers' reset first, and the start's
    // clock: known values, nothing read before the sweep. Controllers
    // that do not come to rest are not reset: they and the clock stay at
    // the sweep's, fetch runs again, and the boot fails by that wait.
    let rollback = |port: &mut F,
                    keeper: &mut K,
                    cache: &mut S,
                    suspended: Option<_>|
     -> Result<(), BootFailure> {
        let suspended = match suspended {
            Some(held) => held,
            None => suspend_fetch(cache, waits.take.suspend, deadline)
                .map_err(|_| FlashFailure::RollbackUnsuspended)?,
        };
        let set_up = port.set_up_controllers(Access::new(), keeper, waits.take.idle, deadline);
        if set_up.is_ok() {
            F::set_start_clock(keeper, Access::new());
        }
        resume_fetch(cache, suspended);
        set_up.map_err(BootFailure::from)
    };
    let timing = match swept {
        Ok(timing) => timing,
        Err(failure) => {
            rollback(port, keeper, cache, suspended.take())?;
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
        rollback(port, keeper, cache, None)?;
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
fn sweep<R, F, K, S, X, C>(
    port: &mut F,
    cache: &mut S,
    xip: &X,
    flash: FlashGeometry,
    timings: &[<F as FlashDriver<K>>::Timing],
    prefix: &[u32; PREFIX_WORDS],
    scratch: &[u32],
    verification_pages: usize,
    suspended: &mut Option<crate::cache::SuspendedFetch>,
    waits: TuningWaits,
    deadline: &BootDeadline<'_, C>,
) -> Result<FlashTiming, BootFailure>
where
    R: FlashReader,
    F: FlashPort<Block = R::Block> + FlashDriver<K>,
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
        port.apply_timing(Access::new(), timing, TimedReads::CommandPort);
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
        port.apply_timing(Access::new(), timing, TimedReads::CommandPortAndCache);
        if let Some(held) = suspended.take() {
            resume_fetch(cache, held);
        }
        let page = verification_pages
            .checked_add(candidate)
            .ok_or(FlashFailure::TuningRegion)?;
        if page_matches(xip, scratch, page)? {
            cache_mask |= bit;
        }
        *suspended = Some(suspend_fetch(cache, waits.take.suspend, deadline)?);
    }
    let usable = direct_mask & cache_mask;
    let best = select_window(usable, timings.len()).ok_or(FlashFailure::NoStableWindow)?;
    let chosen = timings
        .get(best)
        .copied()
        .ok_or(FlashFailure::NoStableWindow)?;
    port.apply_timing(Access::new(), chosen, TimedReads::CommandPortAndCache);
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
