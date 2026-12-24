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

/// Load a word there. It is expected not to return: the hart takes an access fault,
/// which the trap entry records and which resets the chip.
///
/// The word is used, or the compiler loads into `zero`, and of such a load this hart
/// reports no fault (HW_S31_UNMAPPED_LOAD_20261224).
#[inline(never)]
pub fn load(window: Window) {
    let pointer = core::ptr::with_exposed_provenance::<u32>(address(window) as usize);
    // SAFETY: the address is aligned to a word and lies in a page that no MMU entry
    // maps, so no value of this program lies there and nothing writes it. The load
    // changes no memory: it faults, which the trap entry takes, or gives a word.
    let word = unsafe { pointer.read_volatile() };
    core::hint::black_box(word);
}
