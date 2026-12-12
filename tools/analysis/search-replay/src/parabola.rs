//! A parabola's vertex: for each component in turn, three or five points
//! evenly spaced about the start, the vertex of the parabola through them
//! (by least squares for five), then the same about that vertex at half
//! the spacing; the second vertex is the result.
//!
//! Where the points curve the wrong way or the vertex lies beyond them,
//! the least point measured becomes the centre and the fit repeats, at
//! most [`MOVES`] times; the least point measured is then the result.

use crate::{Component, Measure, Word};

/// The points of one fit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Points {
    Three,
    Five,
}

impl Points {
    /// How many points a fit measures.
    pub const fn count(self) -> usize {
        self.offsets().len()
    }

    /// The offsets of the points, in units of the spacing.
    const fn offsets(self) -> &'static [i32] {
        match self {
            Self::Three => &[-1, 0, 1],
            Self::Five => &[-2, -1, 0, 1, 2],
        }
    }
}

/// The first fit's spacing, in codes.
pub const SPACING: u16 = 8;
/// The fits about a new centre at most, each refinement.
pub const MOVES: u8 = 4;

/// The word a parabola search answers from `start` with `points` a fit.
pub fn search(measure: &mut impl Measure, start: Word, points: Points) -> Word {
    let mut working = start;
    for component in Component::BOTH {
        let mut centre = component.of(start);
        for spacing in [SPACING, SPACING / 2] {
            centre = fit(measure, component, working, centre, spacing, points);
        }
        working = component.with(working, centre);
    }
    working
}

/// The vertex about `centre` at `spacing`, moving the centre to the least
/// point while the fit has none.
fn fit(
    measure: &mut impl Measure,
    component: Component,
    working: Word,
    mut centre: u16,
    spacing: u16,
    points: Points,
) -> u16 {
    let mut least = (u16::MAX, centre);
    for _ in 0..MOVES {
        let mut readings = Vec::new();
        for &offset in points.offsets() {
            let code = code_at(centre, offset, spacing);
            let power = measure.measure(component, component.with(working, code));
            least = least.min((power, code));
            readings.push((offset, i64::from(power)));
        }
        match vertex(&readings, points).ok() {
            Some(units) => return offset_code(centre, units, spacing),
            None => {
                if least.1 == centre {
                    return centre;
                }
                centre = least.1;
            }
        }
    }
    least.1
}

/// The code `offset` spacings from `centre`.
fn code_at(centre: u16, offset: i32, spacing: u16) -> u16 {
    let delta = offset.saturating_mul(i32::from(spacing));
    u16::try_from(i32::from(centre).saturating_add(delta)).unwrap_or(centre)
}

/// The code `units` hundredths of a spacing from `centre`, rounded.
fn offset_code(centre: u16, units: i64, spacing: u16) -> u16 {
    let delta = units
        .saturating_mul(i64::from(spacing))
        .saturating_add(50)
        .div_euclid(100);
    u16::try_from(i64::from(centre).saturating_add(delta)).unwrap_or(centre)
}

/// The vertex of the parabola through `readings`, in hundredths of a
/// spacing from the centre: none where it opens downward or is flat, or
/// lies beyond the outermost points.
pub(crate) fn vertex(readings: &[(i32, i64)], points: Points) -> Result<i64, NoVertex> {
    shape(readings, points).ok_or(NoVertex::Unread)?
}

/// Why a fit gives no vertex.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoVertex {
    /// The points curve downward or not at all.
    NotConvex,
    /// The vertex lies beyond the outermost points.
    Outside,
    /// A reading is missing or the arithmetic overflows.
    Unread,
}

/// The vertex of `readings`' parabola, or why there is none; `None` where
/// a reading is missing or the arithmetic overflows.
fn shape(readings: &[(i32, i64)], points: Points) -> Option<Result<i64, NoVertex>> {
    let y = |offset: i32| {
        readings
            .iter()
            .find(|(at, _)| *at == offset)
            .map(|(_, power)| *power)
    };
    // y = a x^2 + b x + c by least squares over the offsets; the vertex is
    // -b / 2a. For x in -1..=1: a = (y-1 - 2 y0 + y1) / 2, b = (y1 - y-1) / 2.
    // For x in -2..=2: a = (2 y-2 - y-1 - 2 y0 - y1 + 2 y2) / 14,
    // b = (-2 y-2 - y-1 + y1 + 2 y2) / 10.
    let (curvature, slope, reach) = match points {
        Points::Three => {
            let (left, middle, right) = (y(-1)?, y(0)?, y(1)?);
            // -b / 2a = -(right - left) / (2 (left - 2 middle + right)).
            (
                left.checked_sub(middle.checked_mul(2)?)?
                    .checked_add(right)?
                    .checked_mul(2)?,
                right.checked_sub(left)?,
                100,
            )
        }
        Points::Five => {
            let (far_left, left, middle, right, far_right) = (y(-2)?, y(-1)?, y(0)?, y(1)?, y(2)?);
            let a14 = far_left
                .checked_mul(2)?
                .checked_sub(left)?
                .checked_sub(middle.checked_mul(2)?)?
                .checked_sub(right)?
                .checked_add(far_right.checked_mul(2)?)?;
            let b10 = right
                .checked_sub(left)?
                .checked_add(far_right.checked_sub(far_left)?.checked_mul(2)?)?;
            // -b / 2a = -(b10 / 10) / (2 a14 / 14) = -7 b10 / (10 a14).
            (a14.checked_mul(10)?, b10.checked_mul(7)?, 200)
        }
    };
    if curvature <= 0 {
        return Some(Err(NoVertex::NotConvex));
    }
    let units = slope.checked_mul(-100)?.checked_div(curvature)?;
    Some(if units.abs() <= reach {
        Ok(units)
    } else {
        Err(NoVertex::Outside)
    })
}

#[cfg(test)]
mod tests;
