//! The reader of tasks/709, 709/9: an image that the ROM starts from 0x2000 in place of the vendor's loader. It lies in
//! SRAM alone, says what it found in a record there, switches every watchdog off, does the one part that its `--cfg`
//! names, and rests in a loop. No part ends in a reset. The debugger attaches without a reset and reads the record.
//!
//! A measuring image, never merged: raw addresses, each from the register model (`registers/`), and `unsafe` of its own.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};

// The first instructions keep the cycles of the hart, its interrupt threshold and its stack before anything else.
// Hart 1 does not come here: it stands in its reset behind the ROM.
global_asm!(
    ".section .text.entry,\"ax\"",
    ".globl _start",
    "_start:",
    "csrr t0, mcycle",
    "csrr t1, 0x347",
    "csrr t2, mhartid",
    "mv t3, sp",
    "li sp, 0x2f060000",
    "mv a0, t0",
    "mv a1, t1",
    "mv a2, t2",
    "mv a3, t3",
    "li t0, 0x6000",
    "csrs mstatus, t0",
    "la t0, trap",
    "csrw mtvec, t0",
    "call reader",
    "1: j 1b",
    ".balign 64",
    "trap:",
    "li t0, 0x2f020000",
    "csrr t1, mcause",
    "sw t1, 12(t0)",
    "csrr t1, mepc",
    "sw t1, 16(t0)",
    "csrr t1, mtval",
    "sw t1, 20(t0)",
    "2: j 2b",
);

/// The record: magic, the step reached, the words written, and a trap's cause, place and value; then the words.
const RECORD: usize = 0x2f02_0000;
const WORDS: usize = RECORD + 32;

fn rd(a: usize) -> u32 {
    // SAFETY: a register's or a record's address, aligned, of this file's tables alone.
    unsafe { (a as *const u32).read_volatile() }
}
fn wr(a: usize, v: u32) {
    // SAFETY: as `rd`'s; nothing else runs on the chip.
    unsafe { (a as *mut u32).write_volatile(v) }
}
fn set(a: usize, bits: u32) {
    wr(a, rd(a) | bits);
}
fn clear(a: usize, bits: u32) {
    wr(a, rd(a) & !bits);
}
fn cycles() -> u32 {
    let c: u32;
    // SAFETY: a read of the hart's counter.
    unsafe { asm!("csrr {}, mcycle", out(reg) c, options(nomem, nostack)) };
    c
}
fn fence() {
    // SAFETY: an ordering alone.
    unsafe { asm!("fence iorw, iorw", options(nostack)) };
}
fn wait(count: u32) {
    let from = cycles();
    while cycles().wrapping_sub(from) < count {}
}
fn step(n: u32) {
    wr(RECORD + 4, n);
    fence();
}
fn put(v: u32) {
    let n = rd(RECORD + 8);
    wr(WORDS + 4 * n as usize, v);
    wr(RECORD + 8, n.wrapping_add(1));
}

const KEY: u32 = 0x50d8_3aa1;
/// What 1a reads: the watchdogs, before a write.
const DOGS: [usize; 15] = [
    0x2058_7114, 0x2058_711c, 0x2058_0048, 0x2058_004c, 0x2058_0050, 0x2058_1048, 0x2058_104c, 0x2058_1050,
    0x2080_1000, 0x2080_1004, 0x2080_1008, 0x2080_101c, 0x2070_1030, 0x2070_1034, 0x2f07_fc34,
];
/// What the other rows read behind it, still before any write but the watchdogs'.
const FOUND: [usize; 38] = [
    // The analog master's force, gates and maps; the modem's.
    0x2010_f01c, 0x2010_f018, 0x2010_f020, 0x2010_f010, 0x2010_9c04, 0x2010_9c08, 0x2010_9c0c, 0x2058_7040,
    0x2058_71e0, 0x2070_4014, 0x2010_f81c, 0x2010_f820, 0x2010_f800, 0x2010_f804,
    // The bus monitor's gate.
    0x2058_7048,
    // Pins 40, 41 and 42, the outputs of pins 32 up.
    0x2058_20a0, 0x2058_20a4, 0x2058_20a8, 0x2058_3040,
    // The harts' clock: the root, the dividers, the PLLs' calibration, gates and power; hart 1.
    0x2058_7000, 0x2058_7004, 0x2058_7008, 0x2058_700c, 0x2058_7010, 0x2058_7174, 0x2058_9000, 0x2070_401c,
    0x2070_104c, 0x2058_7020, 0x2070_41ec,
    // The regulator, the oscillators, the flash and the PSRAM.
    0x2070_4034, 0x2070_40d0, 0x2070_1000, 0x2071_003c, 0x2058_7064, 0x2058_7068, 0x2050_003c, 0x2050_0178,
];

fn slow_timer() -> u32 {
    set(0x2080_0010, 1 << 27);
    wait(4000);
    rd(0x2080_0014)
}

fn dogs_off() {
    for base in [0x2058_0000, 0x2058_1000] {
        wr(base + 0x64, KEY);
        clear(base + 0x48, 1 << 31 | 1 << 14);
        set(base + 0x48, 1 << 22);
    }
    wr(0x2080_1018, KEY);
    clear(0x2080_1000, 1 << 31 | 1 << 12);
    wr(0x2080_1020, KEY);
    set(0x2080_101c, 1 << 30 | 1 << 18);
}

#[unsafe(no_mangle)]
extern "C" fn reader(cycle: u32, threshold: u32, hart: u32, stack: u32) {
    for n in 0..8 {
        wr(RECORD + 4 * n, 0);
    }
    wr(RECORD, 0x5245_4144);
    step(1);
    for v in [cycle, threshold, hart, stack] {
        put(v);
    }
    for a in DOGS {
        put(rd(a));
    }
    dogs_off();
    step(2);
    // The slow clock's timer, with the cycles at its reading.
    put(slow_timer());
    put(cycles());
    for a in [0x2058_0048, 0x2058_1048, 0x2080_1000, 0x2080_101c] {
        put(rd(a));
    }
    step(3);
    for a in FOUND {
        put(rd(a));
    }
    step(4);
    #[cfg(part = "words")]
    words();
    #[cfg(part = "clock")]
    clock();
    #[cfg(part = "spi0")]
    spi0();
    #[cfg(part = "random")]
    random();
    step(0x99);
}

/// The six analog bytes of evidence/709's script: the master's gate opened, its source as it stands and then the PLL's.
#[cfg(part = "words")]
fn words() {
    const BYTES: [(u32, u32, u32); 6] =
        [(0x6d, 5, 13), (0x6d, 7, 13), (0x6d, 13, 13), (0x6a, 0, 4), (0x6a, 1, 4), (0x0b, 1, 12)];
    // The first run read zeros: behind the ROM the master has no clock without the force or the modem's power state.
    set(0x2010_f01c, 1 << 2);
    for source in [0, 1 << 12] {
        set(0x2010_f018, 1 << 2);
        set(0x2010_9c04, source);
        put(rd(0x2010_9c04));
        let hosts = rd(0x2010_f820);
        for (block, index, bit) in BYTES {
            let control = if hosts >> (bit + 4) & 1 == 1 { 0x2010_f800 } else { 0x2010_f804 };
            wr(0x2010_f81c, !(1 << bit << 2) & 0xff_ffff);
            let free = |looks: u32| (0..looks).any(|_| rd(control) >> 25 & 1 == 0);
            let idle = free(10_000);
            wr(control, block | index << 8);
            let done = free(10_000);
            put(rd(control));
            put(u32::from(idle) | u32::from(done) << 1);
        }
    }
    clear(0x2010_9c04, 1 << 12);
    clear(0x2010_f018, 1 << 2);
    clear(0x2010_f01c, 1 << 2);
}

#[cfg(part = "clock")]
#[inline(always)]
fn update(root: u32, dividers: [u32; 4]) -> (u32, u32) {
    wr(0x2058_7004, dividers[0]);
    wr(0x2058_7008, dividers[1]);
    wr(0x2058_700c, dividers[2]);
    wr(0x2058_7010, dividers[3]);
    wr(0x2058_7000, root);
    fence();
    let from = cycles();
    wr(0x2058_7014, 1);
    let mut looks = 1;
    while rd(0x2058_7014) & 1 == 1 && looks < 1_000_000 {
        looks += 1;
    }
    (cycles().wrapping_sub(from), looks)
}

/// The CPU PLL's calibration from its ties and from its start, and both updates, a hundred times each, by the driver's
/// own order (`drivers/cpu-clock`): the crystal, the pair, the ties, the gate, the active state, the calibration, 10 us,
/// its stop, 320 MHz; then back to the crystal and the PLL off.
#[cfg(part = "clock")]
fn clock() {
    // The harts' regulator and the LP system's at 26 before 320 MHz, as `supply_harts` and `supply_lp_system` write them.
    wr(0x2070_4034, (rd(0x2070_4034) & 0x0000_3ff0) | 1 << 14 | 1 << 18 | 26 << 27);
    let lp = rd(0x2070_40c0) & !(1 << 21 | 0xf << 23 | 0x1f << 27);
    wr(0x2070_40c0, lp | 1 << 22 | 26 << 27);
    put(rd(0x2070_4034));
    put(rd(0x2070_40c0));
    // The crystal, 40 MHz in its reset's dividers, and a slow count of 10 us.
    const CRYSTAL: [u32; 4] = [0, 1, 2, 1];
    let first = update(0, CRYSTAL);
    put(first.0);
    put(first.1);
    for n in 0..100 {
        step(0x100 + n);
        // Off: the ties low, the active state's power off, the calibration stopped.
        set(0x2058_7174, 1 << 3);
        wr(0x2070_40f4, 1 | 1 << 4 | 1 << 8);
        clear(0x2070_401c, 1 << 23 | 1 << 27);
        wait(4000);
        let stale = rd(0x2058_7174);
        clear(0x2070_104c, 0xfff);
        set(0x2070_104c, REFERENCE | FEEDBACK << 4);
        let tied = cycles();
        wr(0x2070_40f4, 1 << 27);
        wr(0x2070_40f4, 1 << 23);
        wr(0x2070_40f4, 1 << 19);
        set(0x2058_9000, 1 << 29);
        set(0x2070_401c, 1 << 23 | 1 << 27);
        let started = cycles();
        clear(0x2058_7174, 1 << 3);
        let mut looks = 1;
        while rd(0x2058_7174) >> 2 & 1 == 0 && looks < 1_000_000 {
            looks += 1;
        }
        let ended = cycles();
        wait(400);
        set(0x2058_7174, 1 << 3);
        let up = if looks < 1_000_000 { update(1, CRYSTAL) } else { (0, 0) };
        let at = rd(0x2058_7000);
        let down = update(0, CRYSTAL);
        for v in [stale, ended.wrapping_sub(tied), ended.wrapping_sub(started), looks, up.0, up.1, at, down.0, down.1] {
            put(v);
        }
    }
}
/// The CPU PLL's pair for 320 MHz, `CPLL_320` of the HAL.
#[cfg(part = "clock")]
const FEEDBACK: u32 = 8;
#[cfg(part = "clock")]
const REFERENCE: u32 = 1;

/// SPI0 behind a close of its interface, right after what makes it read: a load of a line that no cache holds, and a
/// preload of eight lines. A hundred times each, never the same line.
#[cfg(part = "spi0")]
fn spi0() {
    const MANY: u32 = 1_000_000;
    // The first sixteen entries of the flash's map show the first MiB.
    for page in 0..16 {
        wr(0x2050_0380, page);
        wr(0x2050_037c, page | 1 << 12);
    }
    fence();
    put(rd(0x2050_003c));
    put(rd(0x2050_0178));
    // One load alone, whose line is the image's own first: its word is the header's.
    put(rd(0x4000_2000));
    let drained = |from: u32| {
        let seen = rd(0x2050_0178);
        let mut looks = 1;
        let mut busy = seen;
        while busy >> 31 == 0 && looks < MANY {
            busy = rd(0x2050_0178);
            looks += 1;
        }
        (cycles().wrapping_sub(from), looks, seen)
    };
    for n in 0..100usize {
        step(0x200 + n as u32);
        let at = 0x4001_0000 + n * 0x400;
        let shut = rd(0x2050_003c) | 1 << 31;
        fence();
        // SAFETY: a load from a mapped page of the flash's window; its result is dropped, so the hart may go on.
        unsafe { asm!("lw zero, 0({a})", a = in(reg) at, options(nostack)) };
        wr(0x2050_003c, shut);
        let from = cycles();
        let (length, looks, seen) = drained(from);
        wr(0x2050_003c, shut & !(1 << 31));
        fence();
        for v in [length, looks, seen] {
            put(v);
        }
    }
    for n in 0..100usize {
        step(0x300 + n as u32);
        let at = 0x4004_0000 + n * 0x800;
        let shut = rd(0x2050_003c) | 1 << 31;
        wr(0x2c00_00e0, at as u32);
        wr(0x2c00_00e4, 512);
        let from = cycles();
        set(0x2c00_00dc, 1);
        // The close at a place that moves through the preload.
        wait(20 + 40 * (n as u32 % 10));
        let state = rd(0x2c00_00dc);
        wr(0x2050_003c, shut);
        let closed = cycles();
        let (length, looks, seen) = drained(closed);
        wr(0x2050_003c, shut & !(1 << 31));
        let mut left = MANY;
        while rd(0x2c00_00dc) >> 1 & 1 == 0 && left > 0 {
            left -= 1;
        }
        let whole = cycles().wrapping_sub(from);
        for v in [length, looks, seen, state, whole, left] {
            put(v);
        }
    }
}

/// The random words with the fast RC oscillator on, off and on. The oscillator is watched by timer 0 of group 0, which
/// counts it.
#[cfg(part = "random")]
fn random() {
    // The LP system's fast clock from the crystal, so that nothing of ours needs the oscillator.
    put(rd(0x2070_1000));
    wr(0x2070_1000, (rd(0x2070_1000) & !(3 << 26 | 1 << 30)) | 1 << 26);
    wait(4000);
    put(rd(0x2070_1000));
    // Timer 0 of group 0 from the oscillator, by one, up.
    wr(0x2058_7114, (rd(0x2058_7114) & !(3 << 3)) | 1 << 3 | 1 << 5 | 1);
    wr(0x2058_0000, 0xc000_2000);
    let count = || {
        wr(0x2058_000c, 1);
        wait(400);
        let from = rd(0x2058_0004);
        wait(40_000);
        wr(0x2058_000c, 1);
        wait(400);
        rd(0x2058_0004).wrapping_sub(from)
    };
    for on in [true, false, true, false, true] {
        step(if on { 0x401 } else { 0x400 });
        if on { set(0x2070_40d0, 1 << 30) } else { clear(0x2070_40d0, 1 << 30) }
        wait(40_000);
        put(rd(0x2070_40d0));
        put(count());
        // The generator's set-up, `start` of the family's entropy driver with the HAL's profile.
        for again in [false, true] {
            if again || on {
                set(0x2071_003c, 1 << 30);
                set(0x2081_40fc, 1 << 28);
                set(0x2071_003c, 1 << 31);
                clear(0x2071_003c, 1 << 31);
                wr(0x2081_4000, (rd(0x2081_4000) & !0x0fff_ffff) | 0x10 | 0x10 << 5 | 0x1f << 10 | 0x12 << 19);
                wr(0x2081_4004, (rd(0x2081_4004) & !(0x1_fffe | 1 << 30 | 1)) | 1024 << 1);
                set(0x2081_4000, 1 << 29 | 1 << 30 | 1 << 31);
                set(0x2081_4004, 1);
                wait(40_000);
            }
            let (mut same, mut ones, mut zero) = (0u32, 0u32, 0u32);
            let mut last = rd(0x2081_4048);
            let mut or = 0;
            let mut and = u32::MAX;
            for _ in 0..10_000 {
                wait(80);
                let word = rd(0x2081_4048);
                same += u32::from(word == last);
                zero += u32::from(word == 0);
                let mut bits = word;
                while bits != 0 {
                    bits &= bits - 1;
                    ones += 1;
                }
                or |= word;
                and &= word;
                last = word;
            }
            for v in [same, zero, ones, or, and, last, rd(0x2081_402c), rd(0x2081_4004)] {
                put(v);
            }
        }
        put(count());
    }
}

/// The rest of the length that a bootstrap of today loads (37 782 octets, `examples/log`), so that the ROM reads as much as it does for ours.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".pad")]
static PAD: [u32; PAD_WORDS] = [0x5a5a_a5a5; PAD_WORDS];
#[cfg(long)]
const PAD_WORDS: usize = 0x2340;
/// Without it the image ends below 0x8000 of the flash, where the vendor's partition table lies: a long one takes the
/// table's place, and whoever puts the loader back puts the table back too.
#[cfg(not(long))]
const PAD_WORDS: usize = 0x1000;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
