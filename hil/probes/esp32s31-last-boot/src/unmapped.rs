//! A load from a page that nothing maps.

use oer_hil_services_last_boot::{LOADED_AT, Window};
use oer_soc_espressif_esp32s31_hal::system::memory::map;

/// The bytes the load's offset counts in: [`LOADED_AT`] is below it.
const BLOCK: u32 = 1 << 12;

/// The address in the last 4 KiB of each window: the flash's image fills the first
/// pages of its window, and the part's PSRAM lies at the start of its own.
const fn address(window: Window) -> u32 {
    let window = match window {
        Window::Flash => map::FLASH_XIP,
        Window::Psram => map::PSRAM_WINDOW,
    };
    window.end().wrapping_sub(BLOCK).wrapping_add(LOADED_AT)
}

/// Load a word there and drop it. It is used, so that the load has a register in the
/// image and may be watched by a debugger. It lies in its caller: an exception's
/// path reaches no flash.
#[inline(always)]
pub fn load(window: Window) {
    let pointer = core::ptr::with_exposed_provenance::<u32>(address(window) as usize);
    // SAFETY: the address is aligned to a word and lies in a page that no MMU entry
    // maps, so no value of this program lies there and nothing writes it. The load
    // changes no memory: it gives a word, or faults, which the trap entry takes.
    let word = unsafe { pointer.read_volatile() };
    core::hint::black_box(word);
}

/// MEASURE 760/2.
#[inline(never)]
pub fn refused(store: bool, at: u32, times: u8) {
    let pointer = core::ptr::with_exposed_provenance_mut::<u32>(at as usize);
    // SAFETY: a measurement of an address without a device, which the host names.
    unsafe {
        match (store, times) {
            (true, 1) => pointer.write_volatile(0),
            (true, _) => {
                pointer.write_volatile(0);
                pointer.wrapping_add(1).write_volatile(0);
                pointer.wrapping_add(2).write_volatile(0);
            }
            (false, 1) => {
                core::hint::black_box(pointer.read_volatile());
            }
            (false, _) => {
                let one = pointer.read_volatile();
                let two = pointer.wrapping_add(1).read_volatile();
                core::hint::black_box((one, two));
            }
        }
    }
    // Time for a late answer of the bus.
    for turn in 0..10_000_u32 {
        core::hint::black_box(turn);
    }
}
