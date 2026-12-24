#![no_std]
use oer_portable_memory_placement::Ground;

pub const HELD: () = {
    let mut ground = Ground::<8>::new();
    let _ = ground.lay::<[u32; 2]>();
};
#[cfg(ui_reject)]
pub const LARGER: () = {
    let mut ground = Ground::<8>::new();
    let _ = ground.lay::<[u32; 3]>(); // ui-error@outside: E0080: evaluation panicked: the ground is smaller than what is laid on it
};
