//! The flash's timing at the sweep's rate.
//!
//! The flash clock moves to the sweep's rate, and each candidate timing
//! must read back what the boot read at the take's clock: first a direct
//! 128-byte prefix through the command port, then a whole untouched page
//! of the window through the cache. The candidate in the middle of the
//! longest run of at least three that pass both (the first on a tie) is
//! applied; the pages no candidate read must then read back through the
//! cache. Each page is read once, cold, because a rejected candidate can
//! leave corrupted lines in the cache.
//!
//! The clock and each timing are written with both controllers at rest
//! (`AtRest`): the interface is closed and opened around each, since the
//! direct read between two of them goes through the command port, which
//! nothing shows to work behind a closed interface.
//!
//! Any failure brings the controllers to rest, resets them, sets both up
//! and writes the start's clock under a suspended fetch, then fails the
//! boot: nothing is kept from before the sweep to be written back, and
//! nothing falls back to the take's clock. Where fetch cannot be suspended
//! again, nothing is written and the boot fails as `RollbackUnsuspended`;
//! where the controllers do not come to rest, their words and the clock
//! stay as the sweep left them and the boot fails with that wait's name.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:183-383` (the
//! sweep) and `esp-hal/src/flash/tuning.rs:6-53` (its pages and
//! `select_window`, ported here).

use oer_chips_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_chips_esp32s31_ip_spi_mem_c_block::InputTiming;
use oer_chips_family_boot::{
    BootFailure, FlashFailure, WaitFailure,
    cache::{FetchSuspendRegisters, SuspendedFetch, resume_fetch, suspend_fetch},
    flash::FlashTiming,
    wait::{BootDeadline, BootWait},
};
use oer_portable_bounded::Index;
use oer_portable_clock::Clock;
use oer_portable_mmio::{Placement, read_volatile};

use crate::{FLASH_START, Flash, FlashGeometry, Lent, TakeWaits, read, rest::TimedReads};

/// The bytes of a page of the sweep.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:6-23`.
pub const TUNING_PAGE_BYTES: u32 = 4096;

/// A page of the sweep.
pub type TuningPage = [u32; TUNING_PAGE_BYTES as usize / size_of::<u32>()];

/// The direct reference's words: a 128-byte prefix at flash address 0.
const PREFIX_WORDS: usize = 32;

/// The flash pages the sweep compares; nothing else reads them.
pub struct TuningRegion<'a, const PAGES: usize> {
    /// The flash address of the first page.
    pub flash_address: u32,
    /// The pages in the flash's window, as the cache reads them.
    pub mapped: &'a [TuningPage; PAGES],
    /// Where the sweep reads the pages to through the command port before
    /// it changes the clock.
    pub reference: &'a mut [TuningPage; PAGES],
}

/// The named waits of the sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TuningWaits {
    /// One user command.
    pub command: BootWait,
    /// The take's: the fetch suspension, here around the direct reads,
    /// and the controllers at rest before each write.
    pub take: TakeWaits,
}

/// The pages of `pages` no candidate reads, the first ones: at least three
/// beside one for each candidate; or `None` when there are fewer, or when
/// the candidates are none or more than a mask's bits.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:6-23`.
pub(crate) const fn untouched_pages(pages: usize, candidates: usize) -> Option<usize> {
    if candidates == 0 || candidates > u16::BITS as usize {
        return None;
    }
    match pages.checked_sub(candidates) {
        Some(untouched) if untouched >= 3 => Some(untouched),
        _ => None,
    }
}

/// The middle of the longest run of at least three set bits among the
/// candidates' bits of `mask`; a tie keeps the first run.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:25-53`.
pub(crate) fn select_window<const CANDIDATES: usize>(mask: u16) -> Option<Index<CANDIDATES>> {
    let mut longest: Option<(Index<CANDIDATES>, usize)> = None;
    let mut run: Option<(Index<CANDIDATES>, usize)> = None;
    for (candidate, bit) in Index::every().into_iter().zip(bits()) {
        run = (mask & bit != 0).then(|| match run {
            // At most one more than the candidates.
            Some((start, length)) => (start, length.wrapping_add(1)),
            None => (candidate, 1),
        });
        if let Some((_, length)) = run
            && longest.is_none_or(|(_, before)| length > before)
        {
            longest = run;
        }
    }
    longest
        .filter(|(_, length)| *length >= 3)
        // The run's middle lies inside it.
        .map(|(start, length)| start.advance(length / 2))
}

/// One bit for each candidate, the first one's the lowest.
fn bits() -> impl Iterator<Item = u16> + Clone {
    core::iter::successors(Some(1_u16), |bit| bit.checked_mul(2))
}

/// Whether the mapped page reads through the cache as `reference`: each of
/// its words is read once, up to the first that differs.
fn reads_back(mapped: &TuningPage, reference: &TuningPage) -> bool {
    mapped
        .iter()
        .zip(reference)
        .all(|(mapped, reference)| read_volatile(mapped) == *reference)
}

/// What the sweep compares its reads with, and by what waits.
struct Sweep<'a, const PAGES: usize, const CANDIDATES: usize> {
    flash: FlashGeometry,
    timings: &'a [InputTiming; CANDIDATES],
    prefix: &'a [u32; PREFIX_WORDS],
    mapped: &'a [TuningPage; PAGES],
    reference: &'a [TuningPage; PAGES],
    waits: TuningWaits,
}

impl<const PAGES: usize, const CANDIDATES: usize> Sweep<'_, PAGES, CANDIDATES> {
    /// The pages before the candidates' own.
    const UNTOUCHED: usize = match untouched_pages(PAGES, CANDIDATES) {
        Some(pages) => pages,
        None => panic!("a page for each of at most sixteen candidates and three more"),
    };

    /// The pages with their references.
    fn pages(&self) -> impl Iterator<Item = (&TuningPage, &TuningPage)> {
        self.mapped.iter().zip(self.reference)
    }
}

impl<P: Placement, Q: Placement> Flash<P, Q> {
    /// Sweep `timings` at the flash clock's tuning rate and apply the
    /// chosen one, comparing against `region` read into its reference
    /// first. The region's pages are one for each candidate and at least
    /// three more: another shape does not build.
    ///
    /// The caller runs from internal SRAM with interrupts masked and the
    /// branch predictor off: instruction fetch from flash is suspended
    /// while the timing changes.
    ///
    /// # Errors
    ///
    /// A read, a wait or the comparison failed, as the module says: the
    /// controllers and the clock are the take's again, but where fetch
    /// could not be suspended or the controllers did not come to rest.
    pub fn tune<K, S, C, const PAGES: usize, const CANDIDATES: usize>(
        &mut self,
        mut lent: Lent<'_, K, S>,
        flash: FlashGeometry,
        region: TuningRegion<'_, PAGES>,
        timings: &[InputTiming; CANDIDATES],
        waits: TuningWaits,
        deadline: &BootDeadline<'_, C>,
    ) -> Result<FlashTiming, BootFailure>
    where
        K: Placement,
        S: FetchSuspendRegisters,
        C: Clock + ?Sized,
    {
        let TuningRegion {
            flash_address,
            mapped,
            reference,
        } = region;
        let mut prefix = [0_u32; PREFIX_WORDS];
        read(
            &mut self.port,
            flash,
            0,
            &mut prefix,
            waits.command,
            deadline,
        )?;
        read(
            &mut self.port,
            flash,
            flash_address,
            reference.as_flattened_mut(),
            waits.command,
            deadline,
        )?;
        let sweep = Sweep {
            flash,
            timings,
            prefix: &prefix,
            mapped,
            reference,
            waits,
        };
        let mut suspended = Some(suspend_fetch(lent.cache, waits.take.suspend, deadline)?);
        let swept = self.sweep(&mut lent, &sweep, &mut suspended, deadline);
        let timing = match swept {
            Ok(timing) => timing,
            Err(failure) => {
                self.roll_back(&mut lent, suspended.take(), waits.take, deadline)?;
                return Err(failure);
            }
        };
        if let Some(suspended) = suspended.take() {
            resume_fetch(lent.cache, suspended);
        }
        // The pages no candidate read, through the cache at the chosen
        // timing.
        if sweep
            .pages()
            .take(Sweep::<PAGES, CANDIDATES>::UNTOUCHED)
            .all(|(mapped, reference)| reads_back(mapped, reference))
        {
            Ok(timing)
        } else {
            self.roll_back(&mut lent, None, waits.take, deadline)?;
            Err(FlashFailure::CacheMismatch.into())
        }
    }

    /// The clock's change and the candidates' reads, fetch suspended on
    /// entry; on return `suspended` holds the suspension if one is in
    /// force.
    fn sweep<K, S, C, const PAGES: usize, const CANDIDATES: usize>(
        &mut self,
        lent: &mut Lent<'_, K, S>,
        sweep: &Sweep<'_, PAGES, CANDIDATES>,
        suspended: &mut Option<SuspendedFetch>,
        deadline: &BootDeadline<'_, C>,
    ) -> Result<FlashTiming, BootFailure>
    where
        K: Placement,
        S: FetchSuspendRegisters,
        C: Clock + ?Sized,
    {
        let waits = sweep.waits;
        self.at_rest(lent.keeper, waits.take.idle, deadline)?
            .select_tuning_clock();
        let mut direct_mask = 0_u16;
        for (&timing, bit) in sweep.timings.iter().zip(bits()) {
            self.apply(
                lent.keeper,
                timing,
                TimedReads::CommandPort,
                waits,
                deadline,
            )?;
            let mut received = [0_u32; PREFIX_WORDS];
            read(
                &mut self.port,
                sweep.flash,
                0,
                &mut received,
                waits.command,
                deadline,
            )?;
            if received == *sweep.prefix {
                direct_mask |= bit;
            }
        }
        // Each candidate reads its own untouched page, so no cache hit
        // passes it falsely.
        let mut cache_mask = 0_u16;
        let candidates = sweep.timings.iter().zip(bits());
        let pages = sweep.pages().skip(Sweep::<PAGES, CANDIDATES>::UNTOUCHED);
        for ((&timing, bit), (mapped, reference)) in candidates.zip(pages) {
            if direct_mask & bit == 0 {
                continue;
            }
            let reads = TimedReads::CommandPortAndCache;
            self.apply(lent.keeper, timing, reads, waits, deadline)?;
            if let Some(held) = suspended.take() {
                resume_fetch(lent.cache, held);
            }
            if reads_back(mapped, reference) {
                cache_mask |= bit;
            }
            *suspended = Some(suspend_fetch(lent.cache, waits.take.suspend, deadline)?);
        }
        let best = select_window::<CANDIDATES>(cache_mask).ok_or(FlashFailure::NoStableWindow)?;
        let chosen = best.read(sweep.timings);
        let reads = TimedReads::CommandPortAndCache;
        self.apply(lent.keeper, chosen, reads, waits, deadline)?;
        Ok(FlashTiming {
            index: best.to_u8(),
            direct_mask,
            cache_mask,
        })
    }

    /// One candidate applied with the controllers at rest, the interface
    /// open again on return.
    fn apply<K: Placement, C: Clock + ?Sized>(
        &mut self,
        keeper: &mut BootClocks<K>,
        timing: InputTiming,
        reads: TimedReads,
        waits: TuningWaits,
        deadline: &BootDeadline<'_, C>,
    ) -> Result<(), WaitFailure> {
        self.at_rest(keeper, waits.take.idle, deadline)?
            .apply(timing, reads);
        Ok(())
    }

    /// The way back: the take's one set-up, the controllers' reset first,
    /// and the start's clock, known values and nothing read before the
    /// sweep. `suspended` is the suspension in force, if one is.
    ///
    /// # Errors
    ///
    /// Fetch could not be suspended again (a failed suspension undid
    /// itself and left fetch running), or the controllers did not come to
    /// rest: nothing is written, and fetch runs.
    fn roll_back<K, S, C>(
        &mut self,
        lent: &mut Lent<'_, K, S>,
        suspended: Option<SuspendedFetch>,
        waits: TakeWaits,
        deadline: &BootDeadline<'_, C>,
    ) -> Result<(), BootFailure>
    where
        K: Placement,
        S: FetchSuspendRegisters,
        C: Clock + ?Sized,
    {
        let suspended = match suspended {
            Some(held) => held,
            None => suspend_fetch(lent.cache, waits.suspend, deadline)
                .map_err(|_| FlashFailure::RollbackUnsuspended)?,
        };
        let back = self
            .at_rest(lent.keeper, waits.idle, deadline)
            .map(|mut rest| {
                rest.set_up();
                rest.set_clock(FLASH_START);
            });
        resume_fetch(lent.cache, suspended);
        Ok(back?)
    }
}
