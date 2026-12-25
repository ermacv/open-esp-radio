//! MEASURE, not for main: what the L1 cache's counters count, over loads and stores of a known
//! number, before the radio starts; and the pages of numbers the host asks.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use oer_portable_values_bounded::Set;
use oer_soc_espressif_esp32s31_drivers_radio_phy::measured;
use oer_soc_espressif_esp32s31_hal::peripherals::cache_counters::{Bus, CacheCounters};

/// Four of the 64 KiB data cache, in lines.
const LINES: usize = 4096;
/// The words of a data cache line of 64 bytes.
const LINE: usize = 16;
static WALKED: [[AtomicU32; LINE]; LINES] = [const { [const { AtomicU32::new(1) }; LINE] }; LINES];

const WINDOWS: usize = 8;
const NUMBERS: usize = 20;
static KEPT: [[AtomicU32; NUMBERS]; WINDOWS] =
    [const { [const { AtomicU32::new(0) }; NUMBERS] }; WINDOWS];

fn loads(lines: usize, turns: usize) {
    for _ in 0..turns {
        for [word, ..] in WALKED.iter().take(lines) {
            core::hint::black_box(word.load(Relaxed));
        }
    }
}

/// The windows, each of 4 096 accesses to PSRAM but the first two.
fn work(window: usize, on_stack: &[AtomicU32; 256]) {
    match window {
        // Nothing, the window's own cost.
        0 => {}
        // The boot stack's words.
        1 => {
            for _ in 0..16 {
                for word in on_stack {
                    core::hint::black_box(word.load(Relaxed));
                }
            }
        }
        // 256 KiB, a word a line, twice: the second finds none of its lines.
        2 | 3 => loads(4096, 1),
        // 16 KiB, a word a line, 16 times: a miss a line, then hits.
        4 => loads(256, 16),
        // One line.
        5 => loads(1, 4096),
        // Stores over 256 KiB, a word a line: a line read and a line written back each.
        6 => {
            for [word, ..] in &WALKED {
                word.store(2, Relaxed);
            }
        }
        // Loads after them, over the written lines.
        _ => loads(4096, 1),
    }
}

#[inline(never)]
pub(crate) fn run(mut counters: CacheCounters) {
    let on_stack = [const { AtomicU32::new(3) }; 256];
    let geometry = counters.geometry();
    for (window, kept) in KEPT.iter().enumerate() {
        let (cycles, seen) = oer_portable_machine_riscv::interrupt_free(|| {
            counters.start(Set::of_present([
                (true, Bus::Ibus0),
                (true, Bus::Ibus1),
                (true, Bus::Dbus0),
                (true, Bus::Dbus1),
            ]));
            let begun = oer_portable_machine_riscv::cycle32();
            work(window, &on_stack);
            let cycles = oer_portable_machine_riscv::cycle32().since(begun).count();
            (cycles, counters.snapshot())
        });
        let (d0, d1, i0) = (seen.dbus0, seen.dbus1, seen.ibus0);
        let numbers = [
            cycles,
            d0.hits,
            d0.misses,
            d0.conflicts,
            d0.next_level_reads,
            d0.next_level_writes,
            u32::from(d0.overflowed),
            d1.hits,
            d1.misses,
            d1.conflicts,
            d1.next_level_reads,
            d1.next_level_writes,
            i0.hits,
            i0.misses,
            i0.conflicts,
            i0.next_level_reads,
            geometry.l1_dcache.size_bytes.unwrap_or(0),
            geometry.l1_dcache.line_bytes.unwrap_or(0),
            u32::try_from(WALKED.as_ptr().addr()).unwrap_or(0),
            u32::try_from(on_stack.as_ptr().addr()).unwrap_or(0),
        ];
        for (kept, number) in kept.iter().zip(numbers) {
            kept.store(number, Relaxed);
        }
    }
}

fn fill<'a>(out: &mut [u32; 32], cells: impl Iterator<Item = &'a AtomicU32>) {
    for (slot, cell) in out.iter_mut().zip(cells) {
        *slot = cell.load(Relaxed);
    }
}

/// Pages 0 to 7 the cache's windows; 8 the leakage's passes and codes; 9 its sums, 10 the sums
/// above the found code, 11 their squares; 255 begins it.
pub(crate) fn numbers(page: u8) -> [u32; 32] {
    let mut out = [0; 32];
    match page {
        oer_hil_services_radio_pair::LEAKAGE_ON => measured::ON.store(true, Relaxed),
        254 => crate::kept_words::after_the_release(),
        8 => fill(&mut out, measured::PASSES.iter().chain(&measured::CODES)),
        9 => fill(&mut out, measured::SUMS.iter()),
        10 => fill(&mut out, measured::ABOVE.iter()),
        11 => fill(&mut out, measured::SQUARES.iter()),
        window => {
            if let Some(kept) = KEPT.get(usize::from(window)) {
                fill(&mut out, kept.iter());
            }
        }
    }
    out
}
