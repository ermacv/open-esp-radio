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

use oer_ip_espressif_spi_mem_c_block::InputTiming;
use oer_portable_machine_mmio::{Placement, read_volatile};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Deadlines;
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_family_boot::{
    BootFailure, FlashFailure,
    flash::{Candidate, Candidates, FlashTiming, MOST_CANDIDATES},
    mmu::Flash as FlashMemory,
    wait::{BootDeadline, BootWait},
};

use crate::{FLASH_START, FetchSuspended, Flash, FlashGeometry, read, rest::TimedReads};

/// A page of the sweep, as the cache reads it.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:6-23` (4096 bytes).
pub type TuningPage = [u32; 1024];

/// The bytes of a page of the sweep.
pub const TUNING_PAGE_BYTES: Offset = const {
    match Offset::of_usize(size_of::<TuningPage>()) {
        Some(bytes) => bytes,
        None => panic!("a page's bytes fit 32 bits"),
    }
};

/// The direct reference's words: a 128-byte prefix at flash address 0.
const PREFIX_WORDS: usize = 32;

/// The flash pages the sweep compares; nothing else reads them.
pub struct TuningRegion<'a, const PAGES: usize> {
    /// The flash address of the first page.
    pub flash_address: Address<FlashMemory>,
    /// The pages in the flash's window, as the cache reads them.
    pub mapped: &'a [TuningPage; PAGES],
    /// Where the sweep keeps what it compares them with, read through the command port first:
    /// the caller's memory, whatever it holds before.
    pub reference: &'a mut [TuningPage; PAGES],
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

/// The candidate of the constants, each checked at build to fit its field.
const fn candidate<const DIN_MODE: u32, const DIN_NUM: u32, const EXTRA_DUMMY: u32>() -> InputTiming
{
    InputTiming {
        din_mode: U32::constant::<DIN_MODE>(),
        din_num: U32::constant::<DIN_NUM>(),
        extra_dummy: U32::constant::<EXTRA_DUMMY>(),
    }
}

/// The 120-MHz STR timing candidates, in the sweep's order: input delay
/// mode, delay number and extra dummy cycles.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_mspi/mspi_timing_tuning/port/esp32p4/mspi_timing_tuning_configs.h:79`
/// (`MSPI_TIMING_FLASH_CONFIG_TABLE_CORE_CLK_120M_MODULE_CLK_120M_STR_MODE`).
/// This is the related P4 block's table selected for this sweep.
pub const TIMING_CANDIDATES: [InputTiming; 12] = [
    candidate::<2, 0, 1>(),
    candidate::<0, 0, 0>(),
    candidate::<2, 2, 2>(),
    candidate::<2, 1, 2>(),
    candidate::<2, 0, 2>(),
    candidate::<0, 0, 1>(),
    candidate::<2, 2, 3>(),
    candidate::<2, 1, 3>(),
    candidate::<2, 0, 3>(),
    candidate::<0, 0, 2>(),
    candidate::<2, 2, 4>(),
    candidate::<2, 1, 4>(),
];

/// The pages of `pages` no candidate reads, the first ones: at least three
/// beside one for each candidate; or `None` when there are fewer, or when
/// the candidates are none or more than a sweep tries.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:6-23`.
pub(crate) const fn untouched_pages(pages: usize, candidates: usize) -> Option<usize> {
    if candidates == 0 || candidates > MOST_CANDIDATES {
        return None;
    }
    match pages.checked_sub(candidates) {
        Some(untouched) if untouched >= 3 => Some(untouched),
        _ => None,
    }
}

/// The middle of the longest run of at least three candidates of `passed`; a
/// tie keeps the first run.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/tuning.rs:25-53`.
pub(crate) fn select_window<const CANDIDATES: usize>(
    passed: Candidates,
) -> Option<Index<CANDIDATES>> {
    let mut longest: Option<(Index<CANDIDATES>, usize)> = None;
    let mut run: Option<(Index<CANDIDATES>, usize)> = None;
    for (candidate, place) in Index::every().zip(Candidate::every()) {
        run = passed.holds(place).then(|| match run {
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

impl<P: Placement, Q: Placement, K: Placement> Flash<P, Q, K> {
    /// Sweep the profile's timings at the flash clock's tuning rate and
    /// apply the chosen one, comparing against `region` read through the
    /// command port first. The region's pages are one for each candidate
    /// and at least three more: another shape does not build.
    ///
    /// The caller runs from internal SRAM with interrupts masked and the
    /// branch predictor off, and the region's reference lies there too.
    ///
    /// # Errors
    ///
    /// A read, a wait or the comparison failed, as the module says: the
    /// controllers and the clock are the take's again, but where the
    /// controllers did not come to rest.
    pub fn tune<S, C, D, const PAGES: usize, const CANDIDATES: usize>(
        &mut self,
        suspended: &FetchSuspended<'_, S>,
        region: TuningRegion<'_, PAGES>,
        profile: TuningProfile<'_, CANDIDATES>,
        deadline: &BootDeadline<'_, C, D>,
    ) -> Result<FlashTiming, BootFailure>
    where
        S: Placement,
        C: Clock<D> + ?Sized,
        D: Deadlines,
    {
        let TuningRegion {
            flash_address,
            mapped,
            reference,
        } = region;
        let mut prefix = [0_u32; PREFIX_WORDS];
        read(
            &mut self.port,
            profile.flash,
            Address::new(0),
            &mut prefix,
            profile.waits.command,
            deadline,
        )?;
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
            reference,
        };
        let swept = self.sweep(suspended, &sweep, deadline);
        if swept.is_err() {
            // The way back: the take's one set-up, the controllers' reset
            // first, and the start's clock, known values and nothing read
            // before the sweep.
            let mut rest = self.at_rest(suspended, idle, deadline)?;
            rest.set_up();
            rest.set_clock(FLASH_START);
        }
        swept
    }

    /// The clock's change, the candidates' reads, the chosen one applied
    /// and the pages no candidate read compared.
    fn sweep<S, C, D, const PAGES: usize, const CANDIDATES: usize>(
        &mut self,
        suspended: &FetchSuspended<'_, S>,
        sweep: &Sweep<'_, PAGES, CANDIDATES>,
        deadline: &BootDeadline<'_, C, D>,
    ) -> Result<FlashTiming, BootFailure>
    where
        S: Placement,
        C: Clock<D> + ?Sized,
        D: Deadlines,
    {
        let TuningProfile {
            flash,
            timings,
            waits,
        } = sweep.profile;
        self.at_rest(suspended, waits.idle, deadline)?
            .select_tuning_clock();
        let mut direct = Candidates::NONE;
        for (&timing, candidate) in timings.iter().zip(Candidate::every()) {
            self.at_rest(suspended, waits.idle, deadline)?
                .apply(timing, TimedReads::CommandPort);
            let mut received = [0_u32; PREFIX_WORDS];
            read(
                &mut self.port,
                flash,
                Address::new(0),
                &mut received,
                waits.command,
                deadline,
            )?;
            if received == *sweep.prefix {
                direct = direct.with(candidate);
            }
        }
        // Each candidate reads its own untouched page, so no cache hit
        // passes it falsely.
        let mut cached = Candidates::NONE;
        let candidates = timings.iter().zip(Candidate::every());
        let pages = sweep.pages().skip(Sweep::<PAGES, CANDIDATES>::UNTOUCHED);
        for ((&timing, candidate), (mapped, reference)) in candidates.zip(pages) {
            if !direct.holds(candidate) {
                continue;
            }
            self.at_rest(suspended, waits.idle, deadline)?
                .apply(timing, TimedReads::CommandPortAndCache);
            if reads_back(mapped, reference) {
                cached = cached.with(candidate);
            }
        }
        let best = select_window::<CANDIDATES>(cached).ok_or(FlashFailure::NoStableWindow)?;
        self.at_rest(suspended, waits.idle, deadline)?
            .apply(best.read(timings), TimedReads::CommandPortAndCache);
        // The pages no candidate read, through the cache at the chosen
        // timing.
        if sweep
            .pages()
            .take(Sweep::<PAGES, CANDIDATES>::UNTOUCHED)
            .all(|(mapped, reference)| reads_back(mapped, reference))
        {
            Ok(FlashTiming {
                // At most sixteen candidates (`UNTOUCHED`): nothing is clamped.
                chosen: Candidate::clamped(best.get()),
                direct,
                cached,
            })
        } else {
            Err(FlashFailure::CacheMismatch.into())
        }
    }
}
