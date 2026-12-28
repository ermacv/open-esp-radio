//! A measure: which addresses of the image's code lie on the interrupt stack above an interrupted `sp`.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
use oer_hil_services_wifi_port::Paged;
use oer_soc_espressif_family_platform_runtime::{stacks, trap::TrapFrame};

const SAMPLES: usize = 128;
const KEPT: usize = 48;
/// The words that are looked at, at most: a stack to its top.
const STRETCH: usize = 4096;
/// `mepc`, `ra`, the octets to the top with the count found, the level; the addresses; their places.
const WORDS: usize = 4 + 2 * KEPT;

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    static SEEN: [AtomicU32; SAMPLES * WORDS] = zeroed in critical_bss "addresses_seen";
}
oer_soc_espressif_family_platform_runtime::placed_static! {
    static TAKEN: AtomicU32 = AtomicU32::new(0), in critical_data "addresses_taken";
    static TICKS: AtomicU32 = AtomicU32::new(0), in critical_data "addresses_ticks";
}

unsafe extern "C" {
    safe static __runtime_isr_stack_hart0_top: [u8; 0];
    safe static __runtime_text_start: [u8; 0];
    safe static __runtime_text_end: [u8; 0];
    safe static __runtime_isr_text_start: [u8; 0];
    safe static __runtime_isr_text_end: [u8; 0];
    safe static __runtime_hot_text_start: [u8; 0];
    safe static __runtime_hot_text_end: [u8; 0];
}

fn is_code(word: u32) -> bool {
    let at = |mark: &'static [u8; 0]| mark.as_ptr() as u32;
    let ranges = [
        at(&__runtime_text_start)..at(&__runtime_text_end),
        at(&__runtime_isr_text_start)..at(&__runtime_isr_text_end),
        at(&__runtime_hot_text_start)..at(&__runtime_hot_text_end),
    ];
    word & 1 == 0 && ranges.iter().any(|range| range.contains(&word))
}

/// In the handler above every level: look at what it interrupted, where that ran on the interrupt stack.
pub(crate) fn look() {
    TICKS.fetch_add(1, SeqCst);
    let at = TAKEN.load(SeqCst) as usize;
    let Some(frame) = stacks::interrupted_ra() else {
        return;
    };
    // SAFETY: the entry wrote its frame's address there, and nothing is above this level.
    let frame = unsafe { &*(frame as *const TrapFrame) };
    let top = __runtime_isr_stack_hart0_top.as_ptr() as usize;
    let sp = frame.sp as usize;
    if frame.outermost != 0 || at >= SAMPLES || sp >= top {
        return;
    }
    let put = |word: usize, value: u32| {
        if let Some(to) = SEEN.get(at * WORDS + word) {
            to.store(value, SeqCst);
        }
    };
    let above = top - sp;
    let mut found = 0;
    for place in 0..(above / 4).min(STRETCH) {
        // SAFETY: an aligned word of the interrupt stack, below its top.
        let word = unsafe { ((sp + place * 4) as *const u32).read_volatile() };
        if is_code(word) {
            put(4 + found, word);
            put(4 + KEPT + found, place as u32);
            found += 1;
            if found == KEPT {
                break;
            }
        }
    }
    put(0, frame.mepc);
    put(1, frame.ra);
    put(2, (above as u32) << 16 | found as u32);
    put(
        3,
        oer_portable_machine_riscv::clic::mpil(frame.mcause as usize)
            .byte()
            .into(),
    );
    TAKEN.store(at as u32 + 1, SeqCst);
}

pub(crate) fn page(at: u16) -> Paged {
    if at == u16::MAX {
        TICKS.store(0, SeqCst);
        TAKEN.store(0, SeqCst);
        return Paged::default();
    }
    let (taken, ticks) = (TAKEN.load(SeqCst), TICKS.load(SeqCst));
    let mut paged = Paged {
        taken: taken as u16,
        ticks,
        ..Paged::default()
    };
    let (index, half) = (usize::from(at / 2), usize::from(at % 2) * 32);
    let word = |at: usize| {
        SEEN.get(index * WORDS + at)
            .map_or(0, |word| word.load(SeqCst))
    };
    if (index as u32) < taken {
        (paged.mepc, paged.ra, paged.level) = (word(0), word(1), word(3) as u8);
        (paged.above, paged.found) = ((word(2) >> 16) as u16, word(2) as u16);
        for i in 0..32 {
            if half + i < KEPT.min(usize::from(paged.found)) {
                paged.words[i] = word(4 + half + i);
                paged.places[i] = word(4 + KEPT + half + i) as u16;
            }
        }
    }
    paged
}
