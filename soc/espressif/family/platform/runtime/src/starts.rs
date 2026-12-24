//! The number of this start, and how many came in a row without a well one.
//!
//! The bootstrap counts the starts
//! ([`starts`](oer_soc_espressif_family_contracts_layout::starts)): one that ends
//! before this runtime counts as any other. The runtime reads the number once, as it
//! enters, and has two words of its own: the last start that was well, and the last that
//! released a secondary hart. A program says when it is well ([`well`]); no library says it
//! for one, but the HIL's agent for its images. What lies between the last well start and this
//! one is how many came in a row, this one among them.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use oer_portable_memory_placement::retained::RetainedCell;
use oer_portable_values_counter::Hertz;
pub use oer_soc_espressif_family_contracts_layout::starts::{Start, Stood};
use oer_soc_espressif_family_contracts_layout::{boot_stage::BootStage, starts};

use crate::last::Before;

oer_soc_espressif_family_contracts_layout::retained_static! {
    static WORDS: start words;
}
oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The last start that was well, checked; zero before any was.
    static WELL: [u32; 2];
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
    /// The last start that released a secondary hart, checked.
    static RELEASED: [u32; 2];
}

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
    let this = starts::number(held).map_or(0, Start::get);
    THIS.store(this, Ordering::SeqCst);
}

fn held() -> starts::StartWords {
    read(&WORDS)
}

fn read(words: &RetainedCell<starts::StartWords>) -> starts::StartWords {
    words.try_lock().map_or([0; 7], |words| {
        oer_portable_machine_mmio::read_volatile(&*words)
    })
}

/// This start's number; none where the bootstrap left none.
pub fn this() -> Option<Start> {
    Start::new(THIS.load(Ordering::SeqCst))
}

/// The slow clock's rate as the bootstrap of this start measured it; none where it left
/// none.
pub fn slow_clock() -> Option<Hertz> {
    rate(&WORDS)
}

fn rate(words: &RetainedCell<starts::StartWords>) -> Option<Hertz> {
    starts::slow_clock_hertz(read(words)).and_then(Hertz::new)
}

/// The program counter each hart had when it was reset into this start, by its number; zero
/// where the chip kept none, and for a secondary hart that the last start did not release: what
/// is kept of it then is of an older one.
pub fn stood() -> Stood {
    of_the_last(starts::stood(held()), this(), &RELEASED)
}

fn of_the_last(stood: Stood, this: Option<Start>, released: &RetainedCell<[u32; 2]>) -> Stood {
    let last = this.and_then(Start::before).map(Start::get);
    let [boot, secondary] = stood;
    let kept = last.is_some() && read_checked(released) == last;
    [boot, if kept { secondary } else { 0 }]
}

/// This start releases a secondary hart.
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub(crate) fn secondary_released() {
    write(&RELEASED, THIS.load(Ordering::SeqCst));
}

fn read_checked(word: &RetainedCell<[u32; 2]>) -> Option<u32> {
    word.try_lock()
        .and_then(|held| starts::read(oer_portable_machine_mmio::read_volatile(&*held)))
}

/// The stage the start before this one reached last; none where memory held none.
pub(crate) fn found() -> Option<BootStage> {
    starts::found(held())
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
        write(&RELEASED, 0);
    }
    let before = Before::of(&crate::last::end(), count);
    ENDS_WIDE.store(wide(before, count), Ordering::SeqCst);
    count
}

/// Whether a recorded failure of the start that is `starts` in its row ends in the widest reset,
/// by what came `before` it: at the second, the fourth, the eighth and so on by doubling. That
/// reset takes the console's USB off the bus, which a board that fails at every start would
/// otherwise never leave alone for as long as a new image takes to be written.
const fn wide(before: Before, starts: u32) -> bool {
    matches!(before, Before::Failed) && starts.is_power_of_two()
}

/// Ask the next start for the widest reset, where a failure of this one ends in it.
#[cfg(target_arch = "riscv32")]
pub(crate) fn failed() {
    if ENDS_WIDE.load(Ordering::SeqCst) {
        crate::boot_stage::ask_wide_reset();
    }
}

fn counted(this: Start, supply: Supply, well: &RetainedCell<[u32; 2]>) -> u32 {
    let last = read_checked(well);
    match (supply, last.and_then(|last| this.get().checked_sub(last))) {
        (Supply::Kept, Some(rest)) if rest != 0 => rest,
        _ => {
            write(well, this.before().map_or(0, Start::get));
            1
        }
    }
}

/// This start is well: the next is the first of a new row.
pub fn well() {
    write(&WELL, THIS.load(Ordering::SeqCst));
    ENDS_WIDE.store(false, Ordering::SeqCst);
}

fn write(word: &RetainedCell<[u32; 2]>, start: u32) {
    if let Some(mut held) = word.try_lock() {
        // Volatile: the word is read after a reset, never later in this start.
        oer_portable_machine_mmio::write_volatile(&mut *held, starts::checked(start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_of_failures_ends_in_the_widest_reset_at_each_doubling() {
        let row = (1..=20)
            .filter(|&starts| {
                let last = crate::last::End::<()>::InvalidHart { raw: 7 };
                wide(Before::of(&last, starts), starts)
            })
            .collect::<Vec<_>>();
        assert_eq!(row, [2, 4, 8, 16]);
        // The last start hung, or restarted by its own word.
        assert!(!wide(Before::Other, 4));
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
        write(&KEPT, 12);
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
        write(&KEPT, 7);
        assert_eq!(of(Some(start(8))), [1, 2]);
        // The start in between failed before it came to the hart.
        assert_eq!(of(Some(start(9))), [1, 0]);
    }

    #[test]
    fn the_rate_is_what_the_bootstrap_measured_and_a_zero_or_a_torn_word_is_none() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 7];
        }
        let hold = |words| *KEPT.try_lock().unwrap() = words;
        assert_eq!(rate(&KEPT), None, "memory without a start");
        let counted = starts::started([0; 7], None, [0; 2]);
        hold(counted);
        assert_eq!(rate(&KEPT), None, "a start that measured none");
        hold(starts::measured(counted, 152_286));
        assert_eq!(rate(&KEPT).map(Hertz::get), Some(152_286));
        KEPT.try_lock().unwrap()[5] ^= 1;
        assert_eq!(rate(&KEPT), None, "a torn word");
        hold(starts::measured(counted, 0));
        assert_eq!(rate(&KEPT), None, "no clock runs at zero");
    }

    #[test]
    fn a_count_that_began_anew_meets_no_word_of_the_old_one() {
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 2];
        }
        write(&KEPT, 500);
        assert_eq!(counted(Start::FIRST, Supply::Kept, &KEPT), 1);
        assert_eq!(counted(start(2), Supply::Kept, &KEPT), 2);
        KEPT.try_lock().unwrap()[1] ^= 1;
        assert_eq!(counted(start(3), Supply::Kept, &KEPT), 1, "a torn word");
    }
}
