//! The number of this start, and how many came in a row without a well one.
//!
//! The bootstrap counts the starts
//! ([`starts`](oer_soc_espressif_family_starts::words)): one that ends
//! before this runtime counts as any other. The runtime reads the number once, as it
//! enters, and has three words of its own: the last start that was well, the last that did not
//! fail by its record, and the last that released a secondary hart. A program says when it is
//! well ([`well`]); no library says it for one, but the HIL's agent for its images. What lies
//! between the last well start and this one is how many came in a row, this one among them. What
//! lies between the last that did not fail so and this one is how many recorded failures came
//! behind each other, by which the next of them ends in the widest reset or does not.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use oer_portable_memory_placement::retained::RetainedCell;
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_family_starts::words::Mark;
pub use oer_soc_espressif_family_starts::words::{Refused, Start, Stood};
use oer_soc_espressif_family_starts::{stage::BootStage, words};

use crate::last::Before;

oer_soc_espressif_family_contracts_layout::retained_static! {
    static WORDS: start words;
}
oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The last start that was well, under its [`Mark`]; zero before any was.
    static WELL: [u32; 2];
}
oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The last start that did not fail by its record, under its [`Mark`].
    static UNFAILED: [u32; 2];
}
oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// This start's number, zero before the runtime entered. A fatal path reads it
    /// here, where nothing holds it.
    static THIS: AtomicU32 = zeroed in critical_bss "start_number";
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// Whether a recorded failure of this start ends in the widest reset ([`wide`]). A fatal
    /// path reads it.
    static ENDS_WIDE: AtomicBool = zeroed in critical_bss "start_ends_wide";
}

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The last start that released a secondary hart, under its [`Mark`].
    static RELEASED: [u32; 2];
}

const WELL_MARK: Mark = Mark::new(*b"WELL");
const UNFAILED_MARK: Mark = Mark::new(*b"UNFA");
const RELEASED_MARK: Mark = Mark::new(*b"FREE");

/// Whether the retained memory had its supply since the last start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Supply {
    Kept,
    /// A power-on: whatever came before it, the count begins with this start.
    Lost,
}

/// Read the bootstrap's words, as the runtime enters.
pub(crate) fn entered() {
    let held = held();
    let this = held.number().map_or(0, Start::get);
    THIS.store(this, Ordering::SeqCst);
}

fn held() -> words::StartWords {
    read(&WORDS)
}

fn read(words: &RetainedCell<words::StartWords>) -> words::StartWords {
    words.try_lock().map_or(words::StartWords::NONE, |words| {
        oer_portable_machine_mmio::read_volatile(&*words)
    })
}

/// This start's number; none where the bootstrap left none.
pub fn this() -> Option<Start> {
    Start::new(THIS.load(Ordering::SeqCst))
}

/// What the bootstrap of this start said on the console; none where it left nothing of it.
pub fn spoken() -> Option<words::Spoken> {
    held().spoken()
}

/// MEASURE: what the last bootstrap that was asked saw.
pub fn seen() -> [Option<u32>; words::SEEN] {
    held().seen()
}

/// The slow clock's rate as the bootstrap of this start measured it; none where it left
/// none.
pub fn slow_clock() -> Option<Hertz> {
    rate(&WORDS)
}

fn rate(words: &RetainedCell<words::StartWords>) -> Option<Hertz> {
    read(words).slow_clock_hertz().and_then(Hertz::new)
}

/// The program counter each hart had when it was reset into this start, by its number; zero
/// where the chip kept none, and for a secondary hart that the last start did not release: what
/// is kept of it then is of an older one.
pub fn stood() -> Stood {
    of_the_last(held().stood(), this(), &RELEASED)
}

fn of_the_last(stood: Stood, this: Option<Start>, released: &RetainedCell<[u32; 2]>) -> Stood {
    let last = this.and_then(Start::before).map(Start::get);
    let [boot, secondary] = stood;
    let kept = last.is_some() && read_marked(released, RELEASED_MARK) == last;
    [boot, if kept { secondary } else { 0 }]
}

/// This start releases a secondary hart.
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub(crate) fn secondary_released() {
    write(&RELEASED, RELEASED_MARK, THIS.load(Ordering::SeqCst));
}

fn read_marked(word: &RetainedCell<[u32; 2]>, mark: Mark) -> Option<u32> {
    word.try_lock()
        .and_then(|held| mark.read(oer_portable_machine_mmio::read_volatile(&*held)))
}

/// The stage the start before this one reached last; none where memory held none.
pub(crate) fn found() -> Option<BootStage> {
    held().found()
}

/// Why the start before this one refused in its bootstrap; none where it did not.
pub(crate) fn last_refused() -> Option<Refused> {
    held().last_refused()
}

/// How many starts came in a row without a well one, this one among them. It is asked
/// once a start, before the last one's record is printed: by both this start learns what a
/// failure of its own ends in.
///
/// The count begins anew at a power-on, where retained memory holds no word of it, and
/// at the first number of all. There the records go too: they name starts of a count
/// that is gone, and a small number would meet one of them again.
pub fn count(supply: Supply) -> u32 {
    let this = this().unwrap_or(Start::FIRST);
    let count = counted(this, supply, &WELL);
    if this == Start::FIRST {
        crate::panic::forget();
        write(&RELEASED, RELEASED_MARK, 0);
    }
    let before = Before::of(&crate::last::end(), count);
    ENDS_WIDE.store(wide(failures(this, before, &UNFAILED)), Ordering::SeqCst);
    count
}

/// How many starts right behind `this` one failed by their records, by what came `before` it.
/// Any other end among them, a hang too, begins that count anew.
fn failures(this: Start, before: Before, unfailed: &RetainedCell<[u32; 2]>) -> u32 {
    let last = this.before().map_or(0, Start::get);
    match before {
        Before::Failed => {
            let kept = read_marked(unfailed, UNFAILED_MARK);
            match kept.and_then(|kept| last.checked_sub(kept)) {
                Some(failed) if failed != 0 => failed,
                // Memory without a word of it: the last one is the first that is known.
                _ => {
                    write(unfailed, UNFAILED_MARK, last.saturating_sub(1));
                    1
                }
            }
        }
        Before::Other => {
            write(unfailed, UNFAILED_MARK, last);
            0
        }
    }
}

/// Whether a recorded failure of this start, with `failures` of them right behind it, ends in
/// the widest reset: at the second behind each other, the fourth, the eighth and so on by
/// doubling. That reset takes the console's USB off the bus, which a board that fails at every
/// start would otherwise never leave alone for as long as a new image takes to be written.
const fn wide(failures: u32) -> bool {
    match failures.checked_add(1) {
        Some(this) => this > 1 && this.is_power_of_two(),
        None => false,
    }
}

/// Ask the next start for the widest reset, where a failure of this one ends in it.
#[cfg(target_arch = "riscv32")]
pub(crate) fn failed() {
    if ENDS_WIDE.load(Ordering::SeqCst) {
        crate::boot_stage::ask_wide_reset();
    }
}

fn counted(this: Start, supply: Supply, well: &RetainedCell<[u32; 2]>) -> u32 {
    let last = read_marked(well, WELL_MARK);
    match (supply, last.and_then(|last| this.get().checked_sub(last))) {
        (Supply::Kept, Some(rest)) if rest != 0 => rest,
        _ => {
            write(well, WELL_MARK, this.before().map_or(0, Start::get));
            1
        }
    }
}

/// This start is well: the next is the first of a new row.
pub fn well() {
    write(&WELL, WELL_MARK, THIS.load(Ordering::SeqCst));
    ENDS_WIDE.store(false, Ordering::SeqCst);
}

fn write(word: &RetainedCell<[u32; 2]>, mark: Mark, start: u32) {
    if let Some(mut held) = word.try_lock() {
        // Volatile: the word is read after a reset, never later in this start.
        oer_portable_machine_mmio::write_volatile(&mut *held, mark.on(start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The starts among `ends` whose recorded failure ends in the widest reset, each by its
    /// place among the failures behind each other.
    fn wide_ones(
        kept: &RetainedCell<[u32; 2]>,
        first: u32,
        ends: impl IntoIterator<Item = Before>,
    ) -> Vec<u32> {
        (first..)
            .zip(ends)
            .filter_map(|(number, before)| {
                let failures = failures(start(number), before, kept);
                wide(failures).then_some(failures + 1)
            })
            .collect()
    }

    #[test]
    fn failures_behind_each_other_end_in_the_widest_reset_at_each_doubling() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        let row = core::iter::once(Before::Other).chain([Before::Failed; 20]);
        assert_eq!(wide_ones(&KEPT, 5, row), [2, 4, 8, 16]);
    }

    /// A program that never says it is well stands far on in its row when it begins to fail:
    /// its second failure is the second all the same.
    #[test]
    fn the_failures_are_counted_and_not_the_starts() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        let long = [Before::Other; 1_100];
        assert_eq!(wide_ones(&KEPT, 1, long), [0; 0]);
        assert_eq!(wide_ones(&KEPT, 1_101, [Before::Failed; 4]), [2, 4]);
        // A hang among them begins the count anew.
        let broken = [Before::Other, Before::Failed, Before::Other];
        assert_eq!(wide_ones(&KEPT, 1_105, broken), [2]);
        assert_eq!(wide_ones(&KEPT, 1_108, [Before::Failed; 2]), [2]);
    }

    #[test]
    fn a_failure_whose_count_memory_does_not_hold_is_the_first() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        assert_eq!(failures(start(9), Before::Failed, &KEPT), 1);
        assert_eq!(failures(start(10), Before::Failed, &KEPT), 2);
        // Another image's word at that place, and one of a count that is gone.
        *KEPT.try_lock().unwrap() = WELL_MARK.on(3);
        assert_eq!(failures(start(11), Before::Failed, &KEPT), 1);
        write(&KEPT, UNFAILED_MARK, 500);
        assert_eq!(failures(start(12), Before::Failed, &KEPT), 1);
        assert_eq!(failures(start(13), Before::Failed, &KEPT), 2);
    }

    fn start(number: u32) -> Start {
        Start::new(number).unwrap()
    }

    #[test]
    fn starts_count_from_the_last_well_one_and_a_power_on_begins_a_row() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        // Memory without a word of the count, whatever the number.
        assert_eq!(counted(start(9), Supply::Kept, &KEPT), 1);
        assert_eq!(counted(start(10), Supply::Kept, &KEPT), 2);
        // One that ended before its runtime is counted too: nobody asked in it.
        assert_eq!(counted(start(12), Supply::Kept, &KEPT), 4);
        write(&KEPT, WELL_MARK, 12);
        assert_eq!(counted(start(13), Supply::Kept, &KEPT), 1);
        assert_eq!(counted(start(14), Supply::Kept, &KEPT), 2);
        assert_eq!(counted(start(15), Supply::Lost, &KEPT), 1, "a power-on");
        assert_eq!(counted(start(16), Supply::Kept, &KEPT), 2);
    }

    #[test]
    fn a_secondary_hart_s_counter_is_of_the_last_start_where_that_released_it() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        let of = |this| of_the_last([1, 2], this, &KEPT);
        assert_eq!(of(None), [1, 0]);
        assert_eq!(of(Some(Start::FIRST)), [1, 0], "none came before it");
        write(&KEPT, RELEASED_MARK, 7);
        assert_eq!(of(Some(start(8))), [1, 2]);
        // The start in between failed before it came to the hart.
        assert_eq!(of(Some(start(9))), [1, 0]);
    }

    #[test]
    fn the_rate_is_what_the_bootstrap_measured_and_a_zero_is_none() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: words::StartWords;
        }
        let hold = |words| *KEPT.try_lock().unwrap() = words;
        assert_eq!(rate(&KEPT), None, "memory without a start");
        let counted = words::StartWords::NONE.started(None, [0; 2]);
        hold(counted);
        assert_eq!(rate(&KEPT), None, "a start that measured none");
        hold(counted.measured(152_286));
        assert_eq!(rate(&KEPT).map(Hertz::get), Some(152_286));
        hold(counted.measured(0));
        assert_eq!(rate(&KEPT), None, "no clock runs at zero");
    }

    #[test]
    fn a_count_that_began_anew_meets_no_word_of_the_old_one() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        write(&KEPT, WELL_MARK, 500);
        assert_eq!(counted(Start::FIRST, Supply::Kept, &KEPT), 1);
        assert_eq!(counted(start(2), Supply::Kept, &KEPT), 2);
        KEPT.try_lock().unwrap()[1] ^= 1;
        assert_eq!(counted(start(3), Supply::Kept, &KEPT), 1, "a torn word");
    }
}
