//! The data cache at both harts' work: hart 1 polls one word of the PSRAM, hart 0 reads a
//! memory the cache does not hold and takes the time of each read.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_hil_services_hart_1::{Lies, MOST_READS};
use oer_portable_machine_riscv::{HartCycles, cycle32, cycle64, fence};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_hal::system::memory::map;

/// The words of a line of the data cache.
const WORDS: usize = 16;
/// The lines hart 0 walks: with a word of each in turn, a line is asked for again after
/// all the others, 128 KiB on.
const LINES: usize = 2_048;

/// The word hart 1 polls, by its place in a line of its own: bit 4 of its address is set.
#[repr(C, align(64))]
struct Polled {
    before: [u32; 4],
    word: AtomicU32,
}

const _: () = {
    if core::mem::offset_of!(Polled, word) != 16 {
        panic!("the polled word's address has bit 4 set");
    }
};

#[repr(C, align(64))]
struct Line([AtomicU32; WORDS]);

struct Asked {
    polled: Polled,
    walked: [Line; LINES],
    /// What hart 1 walks beside hart 0's walk.
    beside: [Line; LINES],
}

/// Both lie in the PSRAM, as every static that names no other place, and are one static for
/// it: a small one the compiler joins with others, and one that strict code reads takes them
/// all into the SRAM with it. [`lies`] tells where they came to lie.
static ASKED: Asked = Asked {
    polled: Polled {
        before: [0; 4],
        word: AtomicU32::new(0),
    },
    walked: [const { Line([const { AtomicU32::new(0) }; WORDS]) }; LINES],
    beside: [const { Line([const { AtomicU32::new(0) }; WORDS]) }; LINES],
};

/// Where the polled word lies, and where the walked memory begins.
pub fn places() -> (u32, u32) {
    let of = |address: usize| u32::try_from(address).unwrap_or(u32::MAX);
    (
        of(core::ptr::from_ref(&ASKED.polled.word).addr()),
        of(core::ptr::from_ref(&ASKED.walked).addr()),
    )
}

/// Whether both lie behind the data cache, in the PSRAM.
pub fn lies() -> Lies {
    let (polled, walked) = places();
    let inside = |address: u32| {
        let start = u64::from(address);
        map::PSRAM_WINDOW.contains_range(start, start.saturating_add(1))
    };
    if inside(polled) && inside(walked) {
        Lies::Psram
    } else {
        Lies::Elsewhere
    }
}

/// Have hart 1 poll until [`end_polling`], once it is asked to.
pub fn begin_polling() {
    // ORDERING: Relaxed: the word carries nothing but itself, and hart 1 is asked over an
    // exchange after this.
    ASKED.polled.word.store(1, Ordering::Relaxed);
}

/// End hart 1's polling.
pub fn end_polling() {
    // ORDERING: Relaxed: as above; hart 1's answer comes over an exchange.
    ASKED.polled.word.store(0, Ordering::Relaxed);
}

/// Read the word until it is zero: the cycles it took this hart.
///
/// No program may do this (docs/architecture.md, Harts): what it does to the other hart is
/// what is measured. A load and a branch, and nothing more, its address in a register: esp-idf's issue
/// 19682 names this loop. With a pause in it the other hart's misses are served in every
/// arbitration.
#[inline(never)]
pub fn poll() -> Ticks<HartCycles, u64> {
    let word = core::hint::black_box(&ASKED.polled.word);
    let began = cycle64();
    // ORDERING: Relaxed: see `begin_polling`.
    while word.load(Ordering::Relaxed) != 0 {}
    cycle64().since(began)
}

/// What a walk took.
pub struct Walk {
    pub reads: u32,
    pub longest: Ticks<HartCycles>,
    /// From its begin to its end.
    pub cycles: Ticks<HartCycles, u64>,
}

/// Read `reads` words, each of another line than the one before, at most [`MOST_READS`].
pub fn walk(reads: u32) -> Walk {
    let asked = reads.min(MOST_READS);
    walk_in(&ASKED.walked, |reads| reads >= asked)
}

/// One load of hart 0's walk, its `at`-th.
pub fn load(at: u32) -> Ticks<HartCycles> {
    let at = at as usize;
    let word = ASKED
        .walked
        .get(at % LINES)
        .and_then(|line| line.0.get((at / LINES) % WORDS));
    let start = cycle32();
    if let Some(word) = word {
        // ORDERING: Relaxed: nobody writes the memory.
        let _read = word.load(Ordering::Relaxed);
    }
    fence();
    cycle32().since(start)
}

/// Walk a memory as large beside it until `is_over`: hart 1's.
pub fn walk_beside(is_over: impl Fn() -> bool) -> Walk {
    walk_in(&ASKED.beside, |_| is_over())
}

#[inline(never)]
fn walk_in(lines: &[Line; LINES], is_over: impl Fn(u32) -> bool) -> Walk {
    let mut walk = Walk {
        reads: 0,
        longest: Ticks::ZERO,
        cycles: Ticks::ZERO,
    };
    let began = cycle64();
    // The words of a line are asked for in turn, one a round, so that a read's place in
    // its line is each of them.
    for word in (0..WORDS).cycle() {
        for line in lines {
            if is_over(walk.reads) {
                walk.cycles = cycle64().since(began);
                return walk;
            }
            let Some(word) = line.0.get(word) else {
                continue;
            };
            let start = cycle32();
            // ORDERING: Relaxed: nobody writes the memory.
            let _read = word.load(Ordering::Relaxed);
            // The read is over before the counter is read again.
            fence();
            let took = cycle32().since(start);
            walk.reads = walk.reads.wrapping_add(1);
            walk.longest = walk.longest.max(took);
        }
    }
    walk
}
