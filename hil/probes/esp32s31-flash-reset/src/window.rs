//! One word read through the flash's window.

use oer_ip_espressif_spi_mem_c_block::EntryIndex;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_soc_espressif_esp32s31_drivers_flash::WINDOW;

/// The window's address of the byte at `offset` of the page `entry` maps,
/// `offset` below the page's bytes. The window ends below the last address
/// (`MmuWindow::new`), so nothing wraps.
pub fn address(entry: EntryIndex, offset: Offset) -> Address<Image> {
    let distance = WINDOW
        .page_bytes()
        .get()
        .wrapping_mul(entry.to_u32())
        .wrapping_add(offset.get());
    Address::new(WINDOW.virtual_base().get().wrapping_add(distance))
}

/// The word at `address` of the flash's window, read once.
///
/// The address is a word inside an MMU page of the window
/// ([`WINDOW`]), aligned to four bytes.
/// After the reset the read may never return or may fault: that is what the
/// run asks, and the host names a missing answer. Inlined, so that a
/// function in SRAM reads without a call out of it.
#[inline(always)]
pub fn read(address: Address<Image>) -> u32 {
    let pointer = address.get() as usize as *const u32;
    // SAFETY: the address lies inside the flash's mapped window, which
    // nothing writes, and is aligned to four bytes; a read through the
    // cache has no other effect on memory. This probe's program has the
    // whole window (`flash-window`): a page the MMU does not map gives a
    // word that nobody wrote (HW_S31_UNMAPPED_LOAD_20261224).
    unsafe { core::ptr::read_volatile(pointer) }
}
