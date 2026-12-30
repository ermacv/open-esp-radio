//! MEASURE (tasks/757): counts of the radio's passes, never merged.
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub static ROWS: [[AtomicU32; 16]; 5] = [const { [const { AtomicU32::new(0) }; 16] }; 5];

/// This hart's cycles; nought on the computer.
pub fn now() -> u32 {
    #[cfg(target_arch = "riscv32")]
    return crate::cycle32().count();
    #[cfg(not(target_arch = "riscv32"))]
    return 0;
}

pub fn add(row: usize, at: usize, by: u32) {
    if let Some(cell) = ROWS.get(row).and_then(|row| row.get(at.min(15))) {
        cell.fetch_add(by, Relaxed);
    }
}

pub fn read() -> [[u32; 16]; 5] {
    let mut all = [[0; 16]; 5];
    for (to, from) in all.iter_mut().zip(&ROWS) {
        for (to, from) in to.iter_mut().zip(from) {
            *to = from.load(Relaxed);
        }
    }
    all
}
