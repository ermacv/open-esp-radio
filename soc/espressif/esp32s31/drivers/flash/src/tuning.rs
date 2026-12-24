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
//! Core 0's instruction fetch is suspended for the whole sweep, its first
//! reads and its way back included: the caller lends the suspension's
//! proof. The cache's reads go through the data bus, which the suspension
//! leaves running.
//!
//! Any failure brings the controllers to rest, resets them, sets both up
//! and writes the start's clock, then fails the boot: nothing is kept from
//! before the sweep to be written back, and nothing falls back to the
//! take's clock. Where the controllers do not come to rest, their words
//! and the clock stay as the sweep left them and the boot fails with that
//! wait's name.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:183-383` (the
//! sweep) and `esp-hal/src/flash/tuning.rs:6-53` (its pages and
//! `select_window`, ported here). The loads under a shut instruction bus:
//! stand run `evidence/711/2026-12-22-q3-bus-shut-run-2.md` (core 0's
//! loads of the flash window with its instruction bus shut, equal to those
//! with it open).

use oer_portable_machine_mmio::{Placement, read_volatile};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Deadlines;
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_soc_espressif_esp32s31_ip_spi_mem_c_block::InputTiming;
use oer_soc_espressif_family_boot::{
    BootFailure, FlashFailure,
    flash::FlashTiming,
    wait::{BootDeadline, BootWait},
};

use crate::{FLASH_START, FetchSuspended, Flash, FlashGeometry, read, rest::TimedReads};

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
}

/// The named waits of the sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TuningWaits {
    /// One user command.
    pub command: BootWait,
    /// The controllers at rest, before each write.
    pub idle: BootWait,
}

/// What the sweep tries, on what flash and by what waits.
#[derive(Clone, Copy)]
pub struct TuningProfile<'a, const CANDIDATES: usize> {
    /// The flash's size.
    pub flash: FlashGeometry,
    /// The candidates, in the sweep's order.
    pub timings: &'a [InputTiming; CANDIDATES],
    /// The sweep's waits.
    pub waits: TuningWaits,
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

/// What the sweep compares its reads with.
struct Sweep<'a, const PAGES: usize, const CANDIDATES: usize> {
    profile: TuningProfile<'a, CANDIDATES>,
    prefix: &'a [u32; PREFIX_WORDS],
    mapped: &'a [TuningPage; PAGES],
    reference: &'a [TuningPage; PAGES],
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
    /// Sweep the profile's timings at the flash clock's tuning rate and
    /// apply the chosen one, comparing against `region` read through the
    /// command port first. The region's pages are one for each candidate
    /// and at least three more: another shape does not build.
    ///
    /// The caller runs from internal SRAM with interrupts masked and the
    /// branch predictor off. Its stack holds the region's bytes: what the
    /// sweep compares with is this call's own.
    ///
    /// # Errors
    ///
    /// A read, a wait or the comparison failed, as the module says: the
    /// controllers and the clock are the take's again, but where the
    /// controllers did not come to rest.
    pub fn tune<K, S, C, D, const PAGES: usize, const CANDIDATES: usize>(
        &mut self,
        suspended: &FetchSuspended<'_, S>,
        keeper: &mut BootClocks<K>,
        region: TuningRegion<'_, PAGES>,
        profile: TuningProfile<'_, CANDIDATES>,
        deadline: &BootDeadline<'_, C, D>,
    ) -> Result<FlashTiming, BootFailure>
    where
        K: Placement,
        S: Placement,
        C: Clock<D> + ?Sized,
        D: Deadlines,
    {
        let TuningRegion {
            flash_address,
            mapped,
        } = region;
        let mut prefix = [0_u32; PREFIX_WORDS];
        read(
            &mut self.port,
            profile.flash,
            0,
            &mut prefix,
            profile.waits.command,
            deadline,
        )?;
        let mut reference: [TuningPage; PAGES] = [[0; _]; PAGES];
        read(
            &mut self.port,
            profile.flash,
            flash_address,
            reference.as_flattened_mut(),
            profile.waits.command,
            deadline,
        )?;
        let idle = profile.waits.idle;
        let sweep = Sweep {
            profile,
            prefix: &prefix,
            mapped,
            reference: &reference,
        };
        let swept = self.sweep(suspended, keeper, &sweep, deadline);
        if swept.is_err() {
            // The way back: the take's one set-up, the controllers' reset
            // first, and the start's clock, known values and nothing read
            // before the sweep.
            let mut rest = self.at_rest(suspended, keeper, idle, deadline)?;
            rest.set_up();
            rest.set_clock(FLASH_START);
        }
        swept
    }

    /// The clock's change, the candidates' reads, the chosen one applied
    /// and the pages no candidate read compared.
    fn sweep<K, S, C, D, const PAGES: usize, const CANDIDATES: usize>(
        &mut self,
        suspended: &FetchSuspended<'_, S>,
        keeper: &mut BootClocks<K>,
        sweep: &Sweep<'_, PAGES, CANDIDATES>,
        deadline: &BootDeadline<'_, C, D>,
    ) -> Result<FlashTiming, BootFailure>
    where
        K: Placement,
        S: Placement,
        C: Clock<D> + ?Sized,
        D: Deadlines,
    {
        let TuningProfile {
            flash,
            timings,
            waits,
        } = sweep.profile;
        self.at_rest(suspended, keeper, waits.idle, deadline)?
            .select_tuning_clock();
        let mut direct_mask = 0_u16;
        for (&timing, bit) in timings.iter().zip(bits()) {
            self.at_rest(suspended, keeper, waits.idle, deadline)?
                .apply(timing, TimedReads::CommandPort);
            let mut received = [0_u32; PREFIX_WORDS];
            read(
                &mut self.port,
                flash,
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
        let candidates = timings.iter().zip(bits());
        let pages = sweep.pages().skip(Sweep::<PAGES, CANDIDATES>::UNTOUCHED);
        for ((&timing, bit), (mapped, reference)) in candidates.zip(pages) {
            if direct_mask & bit == 0 {
                continue;
            }
            self.at_rest(suspended, keeper, waits.idle, deadline)?
                .apply(timing, TimedReads::CommandPortAndCache);
            if reads_back(mapped, reference) {
                cache_mask |= bit;
            }
        }
        let best = select_window::<CANDIDATES>(cache_mask).ok_or(FlashFailure::NoStableWindow)?;
        self.at_rest(suspended, keeper, waits.idle, deadline)?
            .apply(best.read(timings), TimedReads::CommandPortAndCache);
        // The pages no candidate read, through the cache at the chosen
        // timing.
        if sweep
            .pages()
            .take(Sweep::<PAGES, CANDIDATES>::UNTOUCHED)
            .all(|(mapped, reference)| reads_back(mapped, reference))
        {
            Ok(FlashTiming {
                index: best.to_u8(),
                direct_mask,
                cache_mask,
            })
        } else {
            Err(FlashFailure::CacheMismatch.into())
        }
    }
}
