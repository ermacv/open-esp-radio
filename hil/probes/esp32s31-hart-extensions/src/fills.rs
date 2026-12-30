//! MEASURE (739/13), not for main: which lines of code instruction bus 0 fills. On hart 0.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_extensions::Window;
use oer_portable_machine_riscv::{cycle32, interrupt_free};
use oer_soc_espressif_esp32s31_drivers_cache::{L1Cache, Lines};
use oer_soc_espressif_esp32s31_hal::peripherals::cache::{Bus, CacheCounters};
use oer_soc_espressif_esp32s31_ip_cache_block::{DropInstructions, Work, WriteBack};

core::arch::global_asm!(
    r#"
    // a0 the addresses to call, a1 how many, a2 how often over all of them: the sum of what they gave.
    .option push
    .option norvc
    .section .text.list_walk, "ax", @progbits
    .balign 64
    .global list_walk
    .type list_walk, @function
list_walk:
    mv t6, ra
    mv t5, a0
    li t4, 0
2:  mv t3, t5
    mv t2, a1
1:  lw t1, 0(t3)
    jalr ra, 0(t1)
    add t4, t4, a0
    addi t3, t3, 4
    addi t2, t2, -1
    bnez t2, 1b
    addi a2, a2, -1
    bnez a2, 2b
    mv a0, t4
    mv ra, t6
    jalr zero, 0(ra)
    .size list_walk, . - list_walk
    .option pop
"#
);

unsafe extern "C" {
    fn list_walk(list: *const u32, calls: u32, rounds: u32) -> u32;
}

const LINES: usize = 4096;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
static CODE: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
const CALLS: usize = 384;
static LIST: [AtomicU32; CALLS] = [const { AtomicU32::new(0) }; CALLS];

/// `c.jr ra`, `c.nop`, `cm.push {ra}, -16`, `cm.popret {ra}, 16`, and the two of
/// `{ra, s0}`, `{ra, s0-s1}` and, of 32, `{ra, s0-s3}`.
const RETURNS: u16 = 0x8082;
const NOTHING: u16 = 0x0001;
const PUSHES: [u16; 4] = [0xb842, 0xb852, 0xb862, 0xb882];
const POPS: [u16; 4] = [0xbe42, 0xbe52, 0xbe62, 0xbe82];
/// Where a line is entered, in halves of a word: behind a return that lies at its beginning.
const ENTRY: usize = 4;

/// `jal zero`, `by` octets on.
const fn jumps(by: i32) -> u32 {
    let by = by as u32;
    (by >> 20 & 1) << 31
        | (by >> 1 & 0x3ff) << 21
        | (by >> 11 & 1) << 20
        | (by >> 12 & 0xff) << 12
        | 0x6f
}

/// `c.j`, `by` octets on.
const fn jumps_short(by: i32) -> u16 {
    let b = by as u32;
    (0xa001
        | (b >> 11 & 1) << 12
        | (b >> 4 & 1) << 11
        | (b >> 8 & 3) << 9
        | (b >> 10 & 1) << 8
        | (b >> 6 & 1) << 7
        | (b >> 7 & 1) << 6
        | (b >> 1 & 7) << 3
        | (b >> 5 & 1) << 2) as u16
}

/// A line that gives `n`, left by `kind` at the half `h`.
fn line(kind: u8, h: usize, n: u32) -> [u16; 32] {
    let mut line = [NOTHING; 32];
    line[0] = RETURNS;
    let gives = n << 20 | 0x513;
    line[ENTRY] = gives as u16;
    line[ENTRY + 1] = (gives >> 16) as u16;
    if let 1..=4 = kind {
        line[ENTRY + 2] = PUSHES[usize::from(kind) - 1];
    }
    let here = h as i32 * 2;
    let long = match kind {
        // `jalr zero, -8(t1)`: the walk calls by `t1`.
        6 => Some(0xff83_0067),
        7 => Some(jumps(-here)),
        _ => None,
    };
    match long {
        Some(word) => {
            line[h] = word as u16;
            line[h + 1] = (word >> 16) as u16;
        }
        None => {
            line[h] = match kind {
                0 => RETURNS,
                5 => jumps_short(-here),
                _ => POPS[usize::from(kind) - 1],
            }
        }
    }
    line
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
    let (address, octets) = (CODE.as_ptr().addr() as u32, LINES as u32 * 64);
    if let Ok(lines) = Lines::cover(address, octets) {
        run(cache, WriteBack(lines));
    }
    if let Ok(lines) = Lines::cover(address, octets) {
        run(cache, DropInstructions(lines));
    }
}

/// `asked`: the kind in 7:5 and the half at which the line is left in 4:0.
pub(crate) fn window(counters: &mut CacheCounters, cache: &mut L1Cache, asked: u8) -> Window {
    // How many lines, by doubling; each is left by its octets 60 and 61, or to 63.
    let (kind, lines, h) = (asked >> 5, 1 << (asked & 31), 30);
    let gives = |at: usize| at as u32 * 7 & 0x7ff;
    for (at, words) in CODE.iter().enumerate() {
        // A line between two that are called is entered by nobody.
        let of = line(
            if at % 2 == 0 { kind } else { 0 },
            if at % 2 == 0 { h } else { 8 },
            gives(at),
        );
        for (to, halves) in words.0.iter().zip(of.as_chunks::<2>().0) {
            to.store(u32::from(halves[0]) | u32::from(halves[1]) << 16, Relaxed);
        }
    }
    let mut expected = 0_u32;
    // Each line, and two of the set that the line behind it is of: these stay if nobody asks for that one.
    let mut calls = 0;
    let ats = (0..lines).flat_map(|n| [2 + 2 * n, 3 + 2 * n + 256, 3 + 2 * n + 512]);
    for (at, to) in ats.zip(&LIST) {
        to.store(
            CODE[at].0.as_ptr().addr() as u32 + ENTRY as u32 * 2,
            Relaxed,
        );
        expected += gives(at);
        calls += 1;
    }
    let rounds = 256;
    let mut numbers = [0_u32; 10];
    interrupt_free(|| {
        cold(cache);
        counters.start(Bus::Ibus0.set().union(Bus::Dbus0.set()));
        let begun = cycle32();
        // SAFETY: each address of the list is the entry of a whole function in the code above, which changes a0 alone.
        let sum = unsafe { list_walk(LIST.as_ptr().cast(), calls, rounds) };
        let cycles = cycle32().since(begun).count();
        let seen = counters.snapshot();
        numbers = [
            seen.ibus0.lines_filled,
            calls,
            rounds,
            seen.ibus0.waited.count(),
            cycles,
            u32::from(sum == expected.wrapping_mul(rounds)),
            0,
            0,
            0,
            0,
        ];
    });
    Window { numbers }
}
