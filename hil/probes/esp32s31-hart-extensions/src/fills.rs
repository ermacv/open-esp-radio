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
/// A way of the cache, in lines.
const WAY: usize = 256;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
static CODE: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
const CALLS: usize = 1024;
static LIST: [AtomicU32; CALLS] = [const { AtomicU32::new(0) }; CALLS];

const RETURNS: u32 = 0x0000_8067;
/// The same of two octets, and nothing of two behind it.
const RETURNS_2: u32 = 0x0001_8082;
/// `addi a0, a0, 0`.
const STAYS: u32 = 0x0005_0513;

/// `addi a0, zero, n`.
const fn gives(n: u32) -> u32 {
    n << 20 | 0x513
}

/// `beq` (0) or `bne` (1) of `zero, zero`, `to` words on.
const fn branches(bne: u32, to: i32) -> u32 {
    let by = (to * 4) as u32;
    (by >> 12 & 1) << 31
        | (by >> 5 & 0x3f) << 25
        | bne << 12
        | (by >> 1 & 0xf) << 8
        | (by >> 11 & 1) << 7
        | 0x63
}

/// `jal zero`, `to` words on.
const fn jumps(to: i32) -> u32 {
    let by = (to * 4) as u32;
    (by >> 20 & 1) << 31
        | (by >> 1 & 0x3ff) << 21
        | (by >> 11 & 1) << 20
        | (by >> 12 & 0xff) << 12
        | 0x6f
}

/// The word `at` of a line that `n` is asked of, by the kind of its code, which leaves the line at `w`. Kinds 2 and 3 are
/// entered at word 2 and end at word 1.
fn word(kind: u8, w: usize, n: u32, at: usize) -> u32 {
    let back = 1 - w as i32;
    match (kind, at) {
        (2 | 3, 0) => 0,
        (2 | 3, 1) => RETURNS,
        (2 | 3, 2) | (_, 0) => gives(n),
        (0, _) if at == w => RETURNS,
        (1, _) if at == w => RETURNS_2,
        (2, _) if at == w => jumps(back),
        (3, _) if at == w => branches(0, back),
        // Not taken: to the line behind, or to the one before.
        (4, _) if at == w => branches(1, 16 - w as i32),
        (5, _) if at == w => branches(1, -16 - w as i32),
        (4 | 5, _) if at == w + 1 => RETURNS,
        (6.., 1) => RETURNS,
        // Behind the end nobody comes.
        _ => STAYS,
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
    let (address, octets) = (CODE.as_ptr().addr() as u32, LINES as u32 * 64);
    if let Ok(lines) = Lines::cover(address, octets) {
        run(cache, WriteBack(lines));
    }
    if let Ok(lines) = Lines::cover(address, octets) {
        run(cache, DropInstructions(lines));
    }
}

/// `asked`: the kind in 7:4 and the word at which the line is left in 3:0. 6: three lines of a set in turn, 7: the first of
/// them between the others too, 8: two lines a way apart and a third 64 octets by 2 to the word on.
pub(crate) fn window(counters: &mut CacheCounters, cache: &mut L1Cache, asked: u8) -> Window {
    let (kind, w) = (asked >> 4, usize::from(asked & 15));
    for (line, words) in CODE.iter().enumerate() {
        // A line between two that are called is entered by nobody, and returns at once.
        let called = kind >= 6 || line % 2 == 0;
        for (at, to) in words.0.iter().enumerate() {
            let is = if called {
                word(kind, w, line as u32 * 7 & 0x7ff, at)
            } else {
                RETURNS
            };
            to.store(is, Relaxed);
        }
    }
    let mut calls = 0;
    let mut expected = 0_u32;
    let mut call = |line: usize| {
        let entry = if matches!(kind, 2 | 3) { 8 } else { 0 };
        if let Some(to) = LIST.get(calls) {
            to.store(CODE[line].0.as_ptr().addr() as u32 + entry, Relaxed);
            calls += 1;
            expected += line as u32 * 7 & 0x7ff;
        }
    };
    match kind {
        6 => (0..128).for_each(|set| [0, WAY, 2 * WAY].iter().for_each(|way| call(set + way))),
        7 => {
            (0..128).for_each(|set| [0, WAY, 0, 2 * WAY].iter().for_each(|way| call(set + way)));
        }
        8 => {
            let third = 1 << w;
            let second = if third == WAY { 3 * WAY } else { WAY };
            [0, second, third].iter().for_each(|line| call(*line));
        }
        // The lines of even number, 1 024 of 2 048, 74 on each time; one line is before the first.
        _ => (0..CALLS).for_each(|n| call(2 + n * 74 % 2048)),
    }
    let rounds = if kind == 8 { 256 } else { 16 };
    let mut numbers = [0_u32; 10];
    interrupt_free(|| {
        cold(cache);
        counters.start(Bus::Ibus0.set().union(Bus::Dbus0.set()));
        let begun = cycle32();
        // SAFETY: each address of the list is the entry of a whole function in the code above, which changes a0 alone.
        let sum = unsafe { list_walk(LIST.as_ptr().cast(), calls as u32, rounds) };
        let cycles = cycle32().since(begun).count();
        let seen = counters.snapshot();
        numbers = [
            seen.ibus0.lines_filled,
            calls as u32,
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
