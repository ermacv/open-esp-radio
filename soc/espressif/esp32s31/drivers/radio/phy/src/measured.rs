//! MEASURE, not for main: the power detector's readings at the code the parabola found and at its
//! neighbours within two, ten rounds a component a pass, the five codes of a round in turn.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(false);
pub const CELLS: usize = 6;
pub const OFFSETS: usize = 5;
pub const ROUNDS: u32 = 10;
/// Of a cell (a row's component): its passes; the sum of its readings at each code; and the sums
/// of a pass's difference from the found code and of its square.
pub static PASSES: [AtomicU32; CELLS] = [const { AtomicU32::new(0) }; CELLS];
pub static CODES: [AtomicU32; CELLS] = [const { AtomicU32::new(0) }; CELLS];
pub static SUMS: [AtomicU32; CELLS * OFFSETS] = [const { AtomicU32::new(0) }; CELLS * OFFSETS];
pub static ABOVE: [AtomicU32; CELLS * OFFSETS] = [const { AtomicU32::new(0) }; CELLS * OFFSETS];
pub static SQUARES: [AtomicU32; CELLS * OFFSETS] = [const { AtomicU32::new(0) }; CELLS * OFFSETS];

pub(crate) fn round_of<E>(
    cell: usize,
    code: u16,
    mut measure: impl FnMut(u16) -> Result<u16, E>,
) -> Result<(), E> {
    if !ON.load(Relaxed) {
        return Ok(());
    }
    let mut sums = [0_u32; OFFSETS];
    for _ in 0..ROUNDS {
        for (sum, at) in sums.iter_mut().zip(0_u16..) {
            let reading = measure(code.saturating_add(at).saturating_sub(2))?;
            *sum = sum.wrapping_add(u32::from(reading));
        }
    }
    let [_, _, found, _, _] = sums;
    for (at, sum) in sums.iter().enumerate() {
        let place = cell.wrapping_mul(OFFSETS).wrapping_add(at);
        let above = sum.wrapping_sub(found);
        for (cells, value) in [
            (&SUMS, *sum),
            (&ABOVE, above),
            (&SQUARES, above.wrapping_mul(above)),
        ] {
            if let Some(kept) = cells.get(place) {
                kept.fetch_add(value, Relaxed);
            }
        }
    }
    if let (Some(passes), Some(kept)) = (PASSES.get(cell), CODES.get(cell)) {
        passes.fetch_add(1, Relaxed);
        kept.store(u32::from(code), Relaxed);
    }
    Ok(())
}
