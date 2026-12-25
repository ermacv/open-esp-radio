//! MEASURE: the session of `tasks/752`, request 9: words the host names, a cause raised and
//! cleared by the cycle, and what the MAC's handler does with it.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_radio_pair::{Bench, BenchStep, Benched, Store};
use oer_portable_machine_riscv::cycle32;
use oer_soc_espressif_family_interrupt_table::Leaves;

// ORDERING: Relaxed throughout: one hart, its task and the handler above it.

/// What the handler does: 0 the product's, 1 the clear, 2 leaves the cause.
static MODE: AtomicU32 = AtomicU32::new(0);
static CLEAR: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static ENTRIES: AtomicU32 = AtomicU32::new(0);
static FROM: AtomicU32 = AtomicU32::new(0);
static AT: AtomicU32 = AtomicU32::new(0);

/// The product's entries, and those that saw nothing.
pub(crate) static ALL: AtomicU32 = AtomicU32::new(0);
pub(crate) static EMPTY: AtomicU32 = AtomicU32::new(0);

/// Six words around a reset: the limits, then the SRAM's first four.
pub(crate) type Around = [u32; 6];
static AROUND: [[AtomicU32; 6]; 3] = [const { [const { AtomicU32::new(0) }; 6] }; 3];
static STOPS: AtomicU32 = AtomicU32::new(0);
static CHANGED: AtomicU32 = AtomicU32::new(0);

#[expect(unsafe_code, reason = "MEASURE: a word the host names")]
fn read(address: u32) -> u32 {
    // SAFETY: a word that the host names: a register, or the interrupt stack's bottom.
    unsafe { core::ptr::with_exposed_provenance::<u32>(address as usize).read_volatile() }
}

#[expect(
    unsafe_code,
    clippy::multiple_unsafe_ops_per_block,
    reason = "MEASURE: a word the host names"
)]
#[inline(always)]
fn store(to: Store) {
    // SAFETY: a register that the host names.
    unsafe {
        if to.byte {
            core::ptr::with_exposed_provenance_mut::<u8>(to.address as usize)
                .write_volatile(to.value as u8);
        } else {
            core::ptr::with_exposed_provenance_mut::<u32>(to.address as usize)
                .write_volatile(to.value);
        }
    }
}

pub(crate) fn around() -> Around {
    let mut words = [read(0x2010_4c68), read(0x2010_4c6c), 0, 0, 0, 0];
    for (word, at) in words.iter_mut().skip(2).zip(0u32..) {
        *word = read(0x2f00_0000 + 4 * at);
    }
    words
}

fn keep(place: &[AtomicU32; 6], words: Around) {
    for (cell, word) in place.iter().zip(words) {
        cell.store(word, Relaxed);
    }
}

pub(crate) fn first() {
    let [first, ..] = &AROUND;
    keep(first, around());
}

pub(crate) fn stopped(before: Around) {
    let after = around();
    let [_, running, reset] = &AROUND;
    keep(running, before);
    keep(reset, after);
    STOPS.fetch_add(1, Relaxed);
    if before.iter().skip(2).ne(after.iter().skip(2)) {
        CHANGED.fetch_add(1, Relaxed);
    }
}

/// The handler's answer while a bench runs.
#[inline(always)]
pub(crate) fn entered() -> Option<Leaves> {
    let mode = MODE.load(Relaxed);
    if mode == 0 {
        return None;
    }
    if ENTRIES.fetch_add(1, Relaxed) == 0 {
        AT.store(cycle32().count(), Relaxed);
        FROM.store(oer_portable_machine_riscv::read_mepc() as u32, Relaxed);
    }
    if mode == 2 {
        return Some(Leaves::Stands);
    }
    let [address, value] = &CLEAR;
    store(Store {
        address: address.load(Relaxed),
        value: value.load(Relaxed),
        byte: false,
    });
    Some(Leaves::Over)
}

fn arm(mode: u32, clear: Store) {
    let [address, value] = &CLEAR;
    address.store(clear.address, Relaxed);
    value.store(clear.value, Relaxed);
    ENTRIES.store(0, Relaxed);
    MODE.store(mode, Relaxed);
}

fn spin(cycles: u32) {
    let began = cycle32();
    while cycle32().since(began).count() < cycles {}
}

const MICRO: u32 = 320;
const TIMER: u32 = 0x2010_4df0;

/// One raise and one closing store `delay` turns later: the store's address, for the place at
/// which an entry broke in, and the cycle behind it.
#[expect(unsafe_code, reason = "MEASURE: the distance of an entry from a store")]
#[inline(never)]
fn close_once(raise: Store, close: Store, delay: u32) -> (u32, u32) {
    let (mut after, mut cycle): (u32, u32);
    // SAFETY: two stores into registers that the host names, a delay and 256 empty instructions.
    unsafe {
        core::arch::asm!(
            ".option push",
            ".option norvc",
            ".balign 64",
            "sw {rv}, 0({ra})",
            "beqz {k}, 2f",
            "1: addi {k}, {k}, -1",
            "bnez {k}, 1b",
            "2: beqz {byte}, 3f",
            "sb {cv}, 0({ca})",
            "j 4f",
            "3: sw {cv}, 0({ca})",
            "nop",
            "4: csrr {cycle}, mcycle",
            ".rept 256",
            "nop",
            ".endr",
            "la {after}, 4b",
            ".option pop",
            rv = in(reg) raise.value,
            ra = in(reg) raise.address,
            k = inout(reg) delay => _,
            byte = in(reg) u32::from(close.byte),
            cv = in(reg) close.value,
            ca = in(reg) close.address,
            cycle = out(reg) cycle,
            after = out(reg) after,
        );
    }
    (after, cycle)
}

/// `mret` with a previous level of `level` and the interrupt bit as `interrupt` says: the
/// hart's interrupt level after it. Interrupts are off, and the level is put back.
#[expect(
    unsafe_code,
    clippy::fn_params_excessive_bools,
    reason = "MEASURE: what mret takes from mcause"
)]
#[inline(never)]
fn returned(level: u32, interrupt: bool) -> [u32; 2] {
    let own = (oer_portable_machine_riscv::read_mintstatus() as u32) >> 24;
    let cause =
        |level: u32, interrupt: bool| u32::from(interrupt) << 31 | 3 << 28 | level << 16 | 19;
    let (mut after, mut back): (u32, u32);
    // SAFETY: two returns to the next instruction in machine mode, with interrupts off: the
    // second one puts the task's own level back. mepc and mcause are any trap's to overwrite.
    unsafe {
        core::arch::asm!(
            "csrrci {status}, mstatus, 8",
            "csrw mcause, {first}",
            "la {t}, 1f",
            "csrw mepc, {t}",
            "mret",
            ".balign 4",
            "1: csrr {after}, 0xfb1",
            "csrci mstatus, 8",
            "csrw mcause, {second}",
            "la {t}, 2f",
            "csrw mepc, {t}",
            "mret",
            ".balign 4",
            "2: csrr {back}, 0xfb1",
            "csrw mstatus, {status}",
            first = in(reg) cause(level, interrupt),
            second = in(reg) cause(own, true),
            status = out(reg) _,
            t = out(reg) _,
            after = out(reg) after,
            back = out(reg) back,
        );
    }
    [after, back]
}

pub(crate) fn run(request: &Bench) -> Benched {
    match request {
        Bench::Steps(steps) => {
            let mut words = heapless::Vec::new();
            for step in steps {
                match *step {
                    BenchStep::Store(to) => store(to),
                    BenchStep::Read(address) => {
                        // As many words fit as steps.
                        let _fits = words.push(read(address));
                    }
                    BenchStep::Micros(micros) => spin(u32::from(micros) * MICRO),
                }
            }
            Benched::Read(words)
        }
        Bench::Fall {
            raise,
            clear,
            watch: (address, mask),
            trials,
        } => {
            let mut raised = 0u16;
            let mut reads = [0u16; 9];
            let (mut least, mut most) = (u32::MAX, 0);
            for _ in 0..*trials {
                store(*raise);
                spin(2 * MICRO);
                if read(*address) & mask == 0 {
                    continue;
                }
                raised += 1;
                let mut seen = [(0, 0); 8];
                oer_portable_machine_riscv::interrupt_free(|| {
                    store(*clear);
                    let began = cycle32();
                    for place in &mut seen {
                        *place = (read(*address) & mask, cycle32().since(began).count());
                    }
                });
                let fell = seen.iter().position(|(word, _)| *word == 0);
                if let Some(count) = reads.get_mut(fell.unwrap_or(8)) {
                    *count += 1;
                }
                if let Some((_, cycles)) = fell.and_then(|at| seen.get(at)) {
                    least = least.min(*cycles);
                    most = most.max(*cycles);
                }
                spin(2 * MICRO);
            }
            Benched::Fell {
                raised,
                reads,
                least,
                most,
            }
        }
        Bench::Close {
            raise,
            close,
            open,
            clear,
            delay,
            trials,
        } => {
            let (mut before, mut after, mut none, mut again) = (0u16, 0u16, 0u16, 0u16);
            let (mut deepest, mut latest) = (0u32, 0u32);
            for _ in 0..*trials {
                arm(1, *clear);
                // The MAC's own timer raises: its target three microseconds of its clock ahead.
                if raise.address == TIMER {
                    store(Store {
                        address: TIMER + 4,
                        value: read(0x2010_d800).wrapping_add(3),
                        byte: false,
                    });
                }
                let (label, cycle) = close_once(*raise, *close, u32::from(*delay));
                spin(8 * MICRO);
                let entries = ENTRIES.load(Relaxed);
                let from = FROM.load(Relaxed);
                match entries {
                    0 => none += 1,
                    _ if from < label => before += 1,
                    _ => {
                        after += 1;
                        deepest = deepest.max((from - label) / 4);
                        latest = latest.max(AT.load(Relaxed).wrapping_sub(cycle));
                    }
                }
                again += u16::from(entries > 1);
                MODE.store(1, Relaxed);
                store(*clear);
                spin(MICRO);
                store(*open);
                spin(MICRO);
            }
            MODE.store(0, Relaxed);
            Benched::Closed {
                before,
                after,
                none,
                again,
                deepest,
                latest,
            }
        }
        Bench::Stand {
            raise,
            clear,
            open,
            micros,
        } => {
            arm(2, *clear);
            store(*raise);
            spin(u32::from(*micros) * MICRO);
            let closed = ENTRIES.load(Relaxed);
            // Opened again with the cause standing: one entry more.
            store(*open);
            spin(u32::from(*micros) * MICRO);
            let opened = ENTRIES.load(Relaxed);
            store(*clear);
            spin(MICRO);
            store(*open);
            spin(MICRO);
            let cleared = ENTRIES.load(Relaxed);
            MODE.store(0, Relaxed);
            Benched::Stood([closed, opened, cleared])
        }
        Bench::Returned { level, interrupt } => {
            Benched::Level(returned(u32::from(*level), *interrupt))
        }
        Bench::Entries => Benched::Entries {
            all: ALL.swap(0, Relaxed),
            empty: EMPTY.swap(0, Relaxed),
        },
        Bench::Around => {
            let [first, running, reset] = AROUND
                .each_ref()
                .map(|words| words.each_ref().map(|word| word.load(Relaxed)));
            Benched::Around {
                first,
                running,
                reset,
                stops: STOPS.load(Relaxed),
                changed: CHANGED.load(Relaxed),
            }
        }
    }
}
