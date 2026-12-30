//! MEASURE, not for main: what the counters of data bus 0 count over windows of known accesses to the PSRAM, on hart 0.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_extensions::Window;
use oer_portable_machine_riscv::{cycle32, instret64, interrupt_free};
use oer_soc_espressif_esp32s31_drivers_cache::{ARBITRATION, CacheArbitration, L1Cache};
use oer_soc_espressif_esp32s31_hal::peripherals::cache::{Bus, CacheCounters};

const LINES: usize = 4096;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
static WALKED: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
/// As large again: walked before each window, so that none of the window's lines is there.
static BESIDE: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
oer_soc_espressif_family_platform_runtime::placed_static! {
    static NEAR: AtomicU32 = AtomicU32::new(0), in critical_data "measure_near";
}

#[inline(never)]
fn used_at_once(lines: &[Line; LINES]) -> u32 {
    let mut sum = 0_u32;
    for line in lines {
        sum = (sum ^ line.0[0].load(Relaxed)).wrapping_mul(3);
    }
    sum
}

#[inline(never)]
fn chased() -> u32 {
    let mut at = 0_usize;
    for _ in 0..LINES {
        at = WALKED[at % LINES].0[1].load(Relaxed) as usize;
    }
    at as u32
}

#[inline(never)]
fn work(kind: u8) -> u32 {
    match kind {
        1 | 7 => used_at_once(&WALKED),
        2 => chased(),
        3 => {
            let mut sum = 0_u32;
            for line in &WALKED {
                let (a, b) = (line.0[0].load(Relaxed), line.0[2].load(Relaxed));
                sum = sum.wrapping_add(a ^ b);
            }
            sum
        }
        4 => {
            let mut sum = 0_u32;
            for line in &WALKED {
                let a = line.0[0].load(Relaxed);
                NEAR.store(sum, Relaxed);
                sum = sum.wrapping_add(a);
            }
            sum
        }
        5 => {
            let mut sum = 0_u32;
            for four in WALKED.chunks_exact(4) {
                let [a, b, c, d] = four else { continue };
                let (a, b, c, d) = (
                    a.0[0].load(Relaxed),
                    b.0[0].load(Relaxed),
                    c.0[0].load(Relaxed),
                    d.0[0].load(Relaxed),
                );
                sum = sum.wrapping_add(a ^ b).wrapping_add(c ^ d);
            }
            sum
        }
        6 => {
            for line in &WALKED {
                line.0[3].store(7, Relaxed);
            }
            0
        }
        _ => 0,
    }
}

pub(crate) fn window(counters: &mut CacheCounters, cache: &mut L1Cache, asked: u8) -> Window {
    let kind = asked % 8;
    cache.arbitrate(if asked >= 8 {
        CacheArbitration::HoldUntilFetched
    } else {
        ARBITRATION
    });
    let seen = counted(counters, kind);
    cache.arbitrate(ARBITRATION);
    seen
}

fn counted(counters: &mut CacheCounters, kind: u8) -> Window {
    for (at, line) in WALKED.iter().enumerate() {
        line.0[1].store(u32::try_from(at + 1).unwrap_or(0), Relaxed);
    }
    interrupt_free(|| {
        core::hint::black_box(used_at_once(&BESIDE));
        core::hint::black_box(used_at_once(&BESIDE));
        let buses = Bus::Ibus0.set().union(Bus::Dbus0.set());
        counters.start(if kind == 7 {
            buses.union(Bus::Ibus1.set()).union(Bus::Dbus1.set())
        } else {
            buses
        });
        let (begun, retired) = (cycle32(), instret64());
        let value = core::hint::black_box(work(kind));
        let instructions = instret64().wrapping_sub(retired) as u32;
        let cycles = cycle32().since(begun).count();
        let seen = counters.snapshot();
        let [missed, _, _, conflict] = counters.others();
        core::hint::black_box(value);
        Window {
            numbers: [
                cycles,
                instructions,
                seen.dbus0.accesses,
                seen.dbus0.waited.count(),
                seen.dbus0.lines_filled,
                seen.dbus0.lines_written_back,
                seen.ibus0.waited.count(),
                seen.ibus0.lines_filled,
                missed,
                conflict,
            ],
        }
    })
}
