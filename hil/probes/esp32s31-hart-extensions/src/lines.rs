//! MEASURE (770/16), not for main: what a line of code and of data costs by where in it the hart comes, on hart 0.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_extensions::Window;
use oer_portable_machine_riscv::{cycle32, interrupt_free};
use oer_soc_espressif_esp32s31_drivers_cache::{
    ARBITRATION, CacheArbitration, INSTRUCTION_ARBITRATION, L1Cache, Lines,
};
use oer_soc_espressif_esp32s31_hal::peripherals::cache::{Bus, CacheCounters};
use oer_soc_espressif_esp32s31_ip_cache_block::{DropInstructions, Work, WriteBack};

// 2 048 lines of code. Of the first kind each line has eight pairs `li a0, <the pair's number>; ret`; of the second
// fifteen additions of one and a return. The walk calls each fourth line, 256 of them, sixteen times over: they are four
// of a set of two ways, so none is there, and no line behind it is one that is called.
core::arch::global_asm!(
    r#"
    .option push
    .option norvc
    // a0 the first entry, a1 the rounds: the sum of what 256 lines a round gave.
    .section .text.line_walk, "ax", @progbits
    .balign 64
    .global line_walk
    .type line_walk, @function
line_walk:
    mv t6, ra
    mv t5, a0
    li t4, 0
2:  mv t3, t5
    li t2, 256
1:  jalr ra, 0(t3)
    add t4, t4, a0
    addi t3, t3, 256
    addi t2, t2, -1
    bnez t2, 1b
    addi a1, a1, -1
    bnez a1, 2b
    mv a0, t4
    mv ra, t6
    jalr zero, 0(ra)
    .size line_walk, . - line_walk
    .option pop
"#
);

unsafe extern "C" {
    fn line_walk(entry: u32, rounds: u32) -> u32;
}

/// The lines of code, in the PSRAM as the program's own: written once, and by [`evict`] behind the data cache.
static CODE: [Line; 2048] = [const { Line([const { AtomicU32::new(0) }; 16]) }; 2048];

fn run<W: Work>(cache: &mut L1Cache, work: W) {
    if let Ok(idle) = cache.sync_engine().idle()
        && let Ok(mut running) = idle.over(work).start()
    {
        for _ in 0..1_000_000 {
            running = match running.ended() {
                Ok(_) => return,
                Err(running) => running,
            };
        }
    }
}

fn written(cache: &mut L1Cache) {
    if CODE[0].0[1].load(Relaxed) != 0 {
        return;
    }
    const RETURNS: u32 = 0x0000_8067;
    for (n, line) in CODE.iter().enumerate() {
        for (k, word) in line.0.iter().enumerate() {
            let pair = ((n * 8 + k / 2) as u32) & 0x7ff;
            word.store(
                match (n < 1024, k) {
                    (true, k) if k % 2 == 1 => RETURNS,
                    (true, _) => pair << 20 | 0x513,
                    (false, 15) => RETURNS,
                    (false, 0) => 1 << 20 | 0x513,
                    (false, _) => 1 << 20 | 0x5_0513,
                },
                Relaxed,
            );
        }
    }
    let (address, octets) = (CODE.as_ptr().addr() as u32, 2048 * 64);
    if let Ok(lines) = Lines::cover(address, octets) {
        run(cache, WriteBack(lines));
    }
    if let Ok(lines) = Lines::cover(address, octets) {
        run(cache, DropInstructions(lines));
    }
}

static CLAIMED: AtomicU32 = AtomicU32::new(0);
const LINES: usize = 4096;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
static WALKED: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
static BESIDE: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
const TEXT: usize = 368;
/// Of a datagram's: 23 lines.
const TEXT_LINES: usize = 23;
oer_soc_espressif_family_platform_runtime::placed_static! {
    static FROM: [AtomicU32; TEXT] = [const { AtomicU32::new(0) }; TEXT], in critical_data "measure_from";
}

#[inline(never)]
fn load(word: usize, more: bool) -> u32 {
    let mut sum = 0_u32;
    for line in &WALKED {
        sum = sum.wrapping_add(line.0[word].load(Relaxed));
        if more {
            for other in &line.0 {
                sum = (sum ^ other.load(Relaxed)).wrapping_add(1);
            }
        }
    }
    sum
}

#[inline(never)]
fn evict() -> u32 {
    let mut sum = 0_u32;
    // The cache picks who goes by chance: some lines outlive two walks.
    for _ in 0..10 {
        // Nobody writes it, so the compiler would know what is read.
        for line in core::hint::black_box(&BESIDE) {
            sum = (sum ^ line.0[0].load(Relaxed)).wrapping_mul(3);
        }
    }
    sum
}

#[inline(never)]
fn copy(at: usize) {
    for (line, from) in WALKED[at..at + TEXT_LINES]
        .iter()
        .zip(FROM.chunks_exact(16))
    {
        for (to, from) in line.0.iter().zip(from) {
            to.store(from.load(Relaxed), Relaxed);
        }
    }
}

/// 0 to 3: code entered at its first, middle and last pair, and run whole. 4 to 7: a word loaded at the first, the middle
/// and the last place, and the first with all of the line behind it. 8 to 11: a text written: as today, claimed unread,
/// claimed with its fetch, and into lines that are there. 12: as 9, the claim not waited for.
fn work(cache: &mut L1Cache, kind: u8, round: u32, data: [bool; 2]) -> (u32, u32, u32) {
    let at = |offset: u32| (0..256_u32).map(|n| (n * 32 + offset) & 0x7ff).sum::<u32>() * 16;
    let timed = |run: &mut dyn FnMut() -> u32| {
        let begun = cycle32();
        let value = run();
        (cycle32().since(begun).count(), value)
    };
    match kind {
        0..=2 => {
            let pair = [0_u32, 4, 6][usize::from(kind)];
            // SAFETY: the walk calls whole functions of the block, which change a0 alone.
            let (cycles, value) = timed(&mut || unsafe {
                line_walk(CODE[0].0.as_ptr().addr() as u32 + 8 * pair, 16)
            });
            (cycles, value, at(pair))
        }
        3 => {
            // SAFETY: as above.
            let (cycles, value) =
                timed(&mut || unsafe { line_walk(CODE[1024].0.as_ptr().addr() as u32, 16) });
            (cycles, value, 15 * 4096)
        }
        4..=7 => {
            for (n, line) in WALKED.iter().enumerate() {
                for (k, word) in line.0.iter().enumerate() {
                    word.store((n * 16 + k) as u32, Relaxed);
                }
            }
            core::hint::black_box(evict());
            let word = [0, 8, 15, 0][usize::from(kind - 4)];
            cache.order_of_a_line([false; 2], data);
            let begun = cycle32();
            let value = load(word, kind == 7);
            let cycles = cycle32().since(begun).count();
            cache.order_of_a_line([false; 2], [false; 2]);
            // What came wrong stays in no line.
            core::hint::black_box(evict());
            // The same from lines that are not fetched by the walk's order: the sum by words of one line at a time.
            let mut expected = 0_u32;
            for n in 0..LINES as u32 {
                expected = expected.wrapping_add(n * 16 + word as u32);
                if kind == 7 {
                    for k in 0..16 {
                        expected = (expected ^ (n * 16 + k)).wrapping_add(1);
                    }
                }
            }
            (cycles, value, expected)
        }
        _ => {
            let at = 100;
            for (k, word) in FROM.iter().enumerate() {
                word.store((k as u32).wrapping_mul(0x0101_0101) ^ round, Relaxed);
            }
            for line in &WALKED[at - 1..=at + TEXT_LINES] {
                for word in &line.0 {
                    word.store(0x5a5a_5a5a, Relaxed);
                }
            }
            if kind != 11 {
                core::hint::black_box(evict());
            }
            let address = WALKED[at..].as_ptr().addr() as u32;
            // The copy's own code is there: it ran once over other lines.
            copy(2000);
            if kind != 11 {
                core::hint::black_box(evict());
            }
            cache.order_of_a_line([false; 2], data);
            let begun = cycle32();
            let ended = match kind {
                9 => cache.claim(address, 1472, true),
                10 => cache.claim(address, 1472, false),
                _ => true,
            };
            let claimed = cycle32().since(begun).count();
            copy(at);
            let cycles = cycle32().since(begun).count();
            cache.order_of_a_line([false; 2], [false; 2]);
            let ended = u32::from(ended);
            // Out of the cache and read again: the text, and its neighbours as they were.
            core::hint::black_box(evict());
            let mut wrong = 0_u32;
            for (line, from) in WALKED[at..at + TEXT_LINES]
                .iter()
                .zip(FROM.chunks_exact(16))
            {
                for (is, from) in line.0.iter().zip(from) {
                    wrong += u32::from(is.load(Relaxed) != from.load(Relaxed));
                }
            }
            for line in [&WALKED[at - 1], &WALKED[at + TEXT_LINES]] {
                for word in &line.0 {
                    wrong += u32::from(word.load(Relaxed) != 0x5a5a_5a5a);
                }
            }
            CLAIMED.store(claimed, Relaxed);
            (cycles, wrong + (1 - ended) * 1000, 0)
        }
    }
}

/// `asked`: the kind, 16 for critical word first, 32 for early restart, 64 for the arbitration at 0.
pub(crate) fn window(counters: &mut CacheCounters, cache: &mut L1Cache, asked: u8) -> Window {
    written(cache);
    interrupt_free(|| {
        if asked & 64 != 0 {
            cache.arbitrate(CacheArbitration::HoldUntilFetched);
            cache.arbitrate_instructions(CacheArbitration::HoldUntilFetched);
        }
        let bits = [asked & 16 != 0, asked & 32 != 0];
        let code = asked & 15 < 4;
        cache.order_of_a_line(if code { bits } else { [false; 2] }, [false; 2]);
        let data = if code { [false; 2] } else { bits };
        // Once for the walk's own lines, and once that is told.
        let _ = work(cache, asked & 15, 1, data);
        counters.start(Bus::Ibus0.set().union(Bus::Dbus0.set()));
        let (cycles, value, expected) = work(cache, asked & 15, 2, data);
        let seen = counters.snapshot();
        cache.order_of_a_line([false; 2], [false; 2]);
        cache.arbitrate(ARBITRATION);
        cache.arbitrate_instructions(INSTRUCTION_ARBITRATION);
        Window {
            numbers: [
                cycles,
                u32::from(value == expected),
                seen.ibus0.waited.count(),
                seen.ibus0.lines_filled,
                seen.dbus0.waited.count(),
                seen.dbus0.lines_filled,
                value,
                expected,
                CLAIMED.load(Relaxed),
                0,
            ],
        }
    })
}
