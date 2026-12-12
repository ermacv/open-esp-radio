//! A golden-section search: for each component in turn, over the codes
//! `reach` each way of the start, the two inner points at the golden
//! ratio's cuts are compared and the side beyond the higher one dropped,
//! until at most [`LAST`] codes are left; each of them is measured and the
//! least is the result. A code is measured once: a cut that falls where an
//! earlier one did reads its earlier power.

use std::collections::BTreeMap;

use crate::{Component, Measure, Word};

/// The width at which the search measures every code left.
pub const LAST: u16 = 3;

/// The golden ratio's cut, in thousandths: 1 / phi.
const CUT: u32 = 618;

/// The word a golden-section search over `reach` each way answers from
/// `start`.
pub fn search(measure: &mut impl Measure, start: Word, reach: u16) -> Word {
    let mut working = start;
    for component in Component::BOTH {
        let centre = component.of(start);
        let mut read = BTreeMap::new();
        let mut power = |code: u16, measure: &mut _| -> u16 {
            *read.entry(code).or_insert_with(|| {
                Measure::measure(measure, component, component.with(working, code))
            })
        };
        let mut low = centre.saturating_sub(reach);
        let mut high = centre.saturating_add(reach);
        while high.saturating_sub(low) > LAST {
            let (left, right) = cuts(low, high);
            if power(left, measure) <= power(right, measure) {
                high = right;
            } else {
                low = left;
            }
        }
        let mut least = (u16::MAX, centre);
        for code in low..=high {
            least = least.min((power(code, measure), code));
        }
        working = component.with(working, least.1);
    }
    working
}

/// The two inner points of `low..=high` at the golden cuts, distinct.
fn cuts(low: u16, high: u16) -> (u16, u16) {
    let width = u32::from(high.saturating_sub(low));
    let inner = u16::try_from(width.saturating_mul(CUT) / 1000).unwrap_or(u16::MAX);
    let left = high.saturating_sub(inner);
    let right = low.saturating_add(inner);
    if left < right {
        (left, right)
    } else {
        (left.saturating_sub(1), left)
    }
}

#[cfg(test)]
mod tests;
