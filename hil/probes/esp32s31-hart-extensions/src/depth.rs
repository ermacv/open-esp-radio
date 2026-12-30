//! MEASURE (770/17), not for main: how far instruction cache 0 loads ahead, by the bits 7:5 of its autoload's word and by
//! the arbitration, over code that runs forward and code that jumps. On hart 0.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_extensions::Window;
use oer_portable_machine_riscv::{cycle32, interrupt_free};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_drivers_cache::{
    CacheArbitration, INSTRUCTION_ARBITRATION, L1Cache, Lines,
};
use oer_soc_espressif_esp32s31_hal::peripherals::cache::{Bus, CacheCounters};
use oer_soc_espressif_esp32s31_hal::system::cores::Cores;
use oer_soc_espressif_esp32s31_ip_cache_block::{DropInstructions, Work, WriteBack};

core::arch::global_asm!(
    r#"
    // a0 the code's beginning, a1 how many calls, a2 how far each is behind the last, a3 the mask of the code's length:
    // the sum of what they gave.
    .option push
    .option norvc
    .section .text.line_walk, "ax", @progbits
    .balign 64
    .global line_walk
    .type line_walk, @function
line_walk:
    mv t6, ra
    mv t5, a0
    li t4, 0
    li t3, 0
1:  add t2, t5, t3
    jalr ra, 0(t2)
    add t4, t4, a0
    add t3, t3, a2
    and t3, t3, a3
    addi a1, a1, -1
    bnez a1, 1b
    mv a0, t4
    mv ra, t6
    jalr zero, 0(ra)
    .size line_walk, . - line_walk
    .option pop
"#
);

unsafe extern "C" {
    fn line_walk(code: u32, calls: u32, far: u32, mask: u32) -> u32;
}

const LINES: usize = 2048;
/// The lines of one stretch of code that runs forward.
const STRETCH: usize = 64;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
/// First the lines that run forward, then those that are jumped to.
static CODE: [Line; 2 * LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; 2 * LINES];

const RETURNS: u32 = 0x0000_8067;
/// `addi a0, zero, 1`, `addi a0, a0, 1`.
const ONE: u32 = 1 << 20 | 0x513;
const MORE: u32 = 1 << 20 | 0x5_0513;

fn word(line: usize, at: usize) -> u32 {
    if line < LINES {
        match (line % STRETCH, at) {
            (0, 0) => ONE,
            (63, 15) => RETURNS,
            _ => MORE,
        }
    } else {
        match at {
            0 => ((line * 7) as u32 & 0x7ff) << 20 | 0x513,
            1 => RETURNS,
            // Nobody comes here.
            _ => 0,
        }
    }
}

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

/// No line of the code is in instruction cache 0, and all of it in the memory.
fn cold(cache: &mut L1Cache) {
    let (address, octets) = (CODE.as_ptr().addr() as u32, 2 * LINES as u32 * 64);
    for _ in 0..1 {
        if let Ok(lines) = Lines::cover(address, octets) {
            run(cache, WriteBack(lines));
        }
        if let Ok(lines) = Lines::cover(address, octets) {
            run(cache, DropInstructions(lines));
        }
    }
}

fn changed() -> u32 {
    let mut changed = 0;
    for (line, words) in CODE.iter().enumerate() {
        for (at, is) in words.0.iter().enumerate() {
            changed += u32::from(is.load(Relaxed) != word(line, at));
        }
    }
    changed
}

/// `asked`: 200 the bits alone. Else the bits 7:5 in 7:5; the arbitration in 4:3, 0, 1 or 2; bit 2 the autoload on; bit 1
/// a hundred rounds for four; bit 0 the jumps.
pub(crate) fn window(
    counters: &mut CacheCounters,
    cache: &mut L1Cache,
    cores: &mut Cores,
    asked: u8,
) -> Window {
    if CODE[0].0[0].load(Relaxed) == 0 {
        for (line, words) in CODE.iter().enumerate() {
            for (at, to) in words.0.iter().enumerate() {
                to.store(word(line, at), Relaxed);
            }
        }
    }
    let mut numbers = [0_u32; 10];
    if asked == 0xff {
        for (bits, out) in numbers.iter_mut().take(8).enumerate() {
            *out = cache.ahead_bits(U32::field::<0>(bits as u32));
        }
        numbers[8] = cache.ahead_bits(U32::field::<0>(0));
        return Window { numbers };
    }
    let bits = u32::from(asked >> 5);
    let arbitration = match asked >> 3 & 3 {
        0 => CacheArbitration::HoldUntilFetched,
        1 => CacheArbitration::ReleaseAfterRequest,
        _ => CacheArbitration::Random,
    };
    let ahead = asked & 4 != 0;
    let rounds = if asked & 2 != 0 { 100 } else { 4 };
    let jumps = asked & 1 != 0;
    interrupt_free(|| {
        cold(cache);
        cores.clear_timeouts();
        cache.arbitrate_instructions(arbitration);
        let base = CODE.as_ptr().addr() as u32;
        let kept = cache.ahead_bits(U32::field::<0>(bits));
        if ahead {
            // The code's own stretch and no other.
            cache.load_ahead(base & !63, 2 * LINES as u32 * 64, U32::field::<0>(0));
            cache.ahead_bits(U32::field::<0>(bits));
        }
        let (code, calls, far, each) = if jumps {
            // 37 lines on each time, over all of them.
            (base + LINES as u32 * 64, LINES as u32, 37 * 64, 0)
        } else {
            (base, (LINES / STRETCH) as u32, STRETCH as u32 * 64, 1023)
        };
        let mask = LINES as u32 * 64 - 1;
        // SAFETY: each call is of a whole function in the code above, which changes a0 alone.
        let walk = || unsafe { line_walk(code, calls * rounds, far, mask) };
        counters.start(Bus::Ibus0.set().union(Bus::Dbus0.set()));
        let begun = cycle32();
        let sum = walk();
        let cycles = cycle32().since(begun).count();
        let seen = counters.snapshot();
        let ended = cache.ahead_off();
        cache.ahead_bits(U32::field::<0>(0));
        cache.arbitrate_instructions(INSTRUCTION_ARBITRATION);
        let [raw, limit] = cores.timeouts();
        let expected = if jumps {
            (0..LINES).map(|n| word(LINES + n, 0) >> 20).sum::<u32>() * rounds
        } else {
            calls * rounds * each
        };
        numbers = [
            cycles / rounds,
            seen.ibus0.lines_filled / rounds,
            seen.ibus0.waited.count() / rounds,
            u32::from(sum == expected),
            raw,
            limit,
            changed(),
            kept,
            u32::from(ended),
            rounds,
        ];
    });
    Window { numbers }
}
