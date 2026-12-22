//! The step scan: the reference search, as the radio's calibration runs
//! it (`soc/espressif/esp32s31/drivers/radio/phy/src/tx/dc_power_detector.rs`,
//! `tx_dc_pwdet_search`).
//!
//! For each component in turn, from the start's code `base`:
//! two prechecks measure `base + 10` and `base - 10`; where one side reads
//! more than 15 above the other, that side's step shrinks by 5 and the
//! precheck repeats, else the prechecks end. The scan then walks up from
//! `base + step up` one code at a time until, from its seventh point, a
//! point reads more than 30 above the least so far, or 50 points; then down
//! from `base - step down` alike. The result is [`result`]: the middle of
//! the codes whose smoothed power lies in the minimum's band.

use crate::{Code, Component, Measure, Word};

/// Prechecks at most, each component.
const PRECHECKS: u8 = 2;
/// Points of a scan's direction at most.
const POINTS: u8 = 50;
/// The prechecks' first step each way.
const STEP: u8 = 10;
/// The step a precheck takes off the higher side.
const NARROWING: u8 = 5;
/// The difference between the prechecks' sides that narrows one.
const IMBALANCE: u16 = 15;
/// The scan's first point that may end it, counted from 0.
const LEAST_POINTS: u8 = 6;
/// How far above the least so far a point ends the scan.
const RISE: u16 = 30;
/// The least width of the minimum's band.
const BAND: u16 = 20;

/// The word the step scan answers from `start`.
pub fn scan(measure: &mut impl Measure, start: Word) -> Word {
    let mut working = start;
    for component in Component::BOTH {
        let base = component.of(start);
        let mut up = STEP;
        let mut down = STEP;
        for _ in 0..PRECHECKS {
            let positive = measure.measure(
                component,
                component.with(working, base.wrapping_add(u16::from(up))),
            );
            let negative = measure.measure(
                component,
                component.with(working, base.wrapping_sub(u16::from(down))),
            );
            if negative.wrapping_add(IMBALANCE) < positive {
                up = up.wrapping_sub(NARROWING);
            } else if negative > positive.wrapping_add(IMBALANCE) {
                down = down.wrapping_sub(NARROWING);
            } else {
                break;
            }
        }
        let mut samples = Vec::new();
        let mut boundary = 0_u8;
        for upward in [true, false] {
            let mut least = u16::MAX;
            let mut offset = 0_u8;
            loop {
                let code = if upward {
                    base.wrapping_add(u16::from(up))
                        .wrapping_add(u16::from(offset))
                } else {
                    base.wrapping_sub(u16::from(down))
                        .wrapping_sub(u16::from(offset))
                };
                working = component.with(working, code);
                let sample = measure.measure(component, working);
                samples.push(sample);
                least = least.min(sample);
                if (offset >= LEAST_POINTS && sample > least.wrapping_add(RISE))
                    || offset.wrapping_add(1) == POINTS
                {
                    break;
                }
                offset = offset.wrapping_add(1);
            }
            if upward {
                boundary = offset;
            }
        }
        working = component.with(
            working,
            result(&mut samples, boundary, Code::new(base), up, down).get(),
        );
    }
    working
}

/// A component's result from its scan's samples, the first `boundary + 1`
/// of them upward: each scan's head takes the lesser of itself and the
/// next point, every other point the greater of itself and the one before;
/// the band is the lesser head's plus the heads' difference, at least
/// [`BAND`]; the result is the middle, rounded up, of the last codes within
/// it each way.
pub fn result(samples: &mut [u16], boundary: u8, base: Code, up: u8, down: u8) -> Code {
    let boundary = usize::from(boundary);
    for index in 0..samples.len() {
        let head = index == 0 || index == boundary.wrapping_add(1);
        let neighbour = if head {
            samples.get(index.wrapping_add(1)).copied()
        } else {
            index
                .checked_sub(1)
                .and_then(|before| samples.get(before).copied())
        };
        if let (Some(neighbour), Some(place)) = (neighbour, samples.get_mut(index))
            && (if head {
                neighbour < *place
            } else {
                *place < neighbour
            })
        {
            *place = neighbour;
        }
    }
    let first = samples.first().copied().unwrap_or_default();
    let first_negative = samples
        .get(boundary.wrapping_add(1))
        .or(samples.last())
        .copied()
        .unwrap_or(first);
    let threshold = first.abs_diff(first_negative).max(BAND);
    let minimum = first.min(first_negative);
    let base = base.get().cast_signed();
    let low_bound = base.wrapping_sub(i16::from(down));
    let mut upper = base.wrapping_add(i16::from(up));
    let mut lower = low_bound;
    let boundary_code = i16::try_from(boundary).unwrap_or(i16::MAX);
    for (index, sample) in samples.iter().enumerate() {
        if *sample <= minimum.wrapping_add(threshold) {
            let index_code = i16::try_from(index).unwrap_or(i16::MAX);
            let mut candidate = base
                .wrapping_add(boundary_code)
                .wrapping_add(1)
                .wrapping_sub(i16::from(down))
                .wrapping_sub(index_code);
            if index <= boundary {
                upper = base.wrapping_add(i16::from(up)).wrapping_add(index_code);
                candidate = low_bound;
            }
            lower = candidate;
        }
    }
    Code::new((upper.wrapping_add(lower).wrapping_add(1) / 2).cast_unsigned())
}

#[cfg(test)]
mod tests;
