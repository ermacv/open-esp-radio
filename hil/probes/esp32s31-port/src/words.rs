//! The MAC's words as they stand.

use oer_hil_services_wifi_port::{PAGE, WORDS};

/// Where the MAC's block lies.
const BASE: usize = 0x2010_4000;

/// Page `page` of [`WORDS`], of a MAC whose clock runs.
pub(crate) fn page(page: u16) -> [[u32; 32]; 3] {
    let mut read = [[0; 32]; 3];
    let offsets = WORDS
        .iter()
        .flat_map(|&(from, count)| (0..count).map(move |at| from + 4 * at));
    let from = usize::from(page).saturating_mul(PAGE);
    for (cell, offset) in read.iter_mut().flatten().zip(offsets.skip(from)) {
        // SAFETY: a word of the MAC's block, whose clock runs, and a read of it changes nothing.
        *cell = unsafe { core::ptr::read_volatile((BASE + offset as usize) as *const u32) };
    }
    read
}
