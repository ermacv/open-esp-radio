//! One word read through the flash's window.

/// The word at `address` of the flash's window, read once.
///
/// The address is a word inside an MMU page of the window
/// (`oer_chips_esp32s31_drivers_flash::WINDOW`), aligned to four bytes.
/// After the reset the read may never return or may fault: that is what the
/// run asks, and the host names a missing answer. Inlined, so that a
/// function in SRAM reads without a call out of it.
#[inline(always)]
pub fn read(address: u32) -> u32 {
    let pointer = address as usize as *const u32;
    // SAFETY: the address lies inside the flash's mapped window, which
    // nothing writes, and is aligned to four bytes; a read through the
    // cache has no other effect on memory. A page the MMU does not map
    // raises the hart's access fault, which the exception path records.
    unsafe { core::ptr::read_volatile(pointer) }
}
