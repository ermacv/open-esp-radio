#![no_std]
use oer_portable_memory_placement::{Ground, Occupied};

pub fn twice(ground: &mut Ground<8>) -> u32 {
    let first = Occupied::fill(ground.lay(), 7);
    #[cfg(ui_reject)]
    let _second = Occupied::fill(ground.lay(), 8_u64); // ui-error: E0499
    *first
}
