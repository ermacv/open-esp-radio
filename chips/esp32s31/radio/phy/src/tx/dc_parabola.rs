//! The decision of the TX DC search through the power detector: three
//! readings a fit, the parabola's vertex through them, and where to look
//! when a fit has none.
//!
//! The search measures one DCO component's code at a time; this module
//! only decides. [`search`] asks its caller's measurement for each code it
//! needs and answers the code to keep, so the caller forces the codes and
//! reads the detector, and nothing here touches hardware.
//!
//! A departure from the vendor of the kind "same result": the vendor scans
//! code by code (`crate::tx::dc_power_detector`'s former scan, pinned
//! esp-phy-lib `phy_txdc_cal_pwdet_new`); this search fits a parabola.
//! SOURCE: the stand record of tasks/653 (oer-notes
//! `research/653-dense-scan-2026-12-12.md`, s31-a, channel 13, 20 MHz):
//! within ±12 codes of the least the detector's reading is a parabola
//! (floor about 1 646, 0.182 a code squared, one reading's noise about 2);
//! the leakage left by the vendor's code and by the parabola's is the same
//! within the noise (1 645.9 against 1 646.4, sd 1.7). The choice of three
//! points twelve codes apart, and of six fits, is the page of tasks/657
//! (`research/657-parabola-search-page-2026-12-12.md`).

use core::num::NonZeroU32;

/// The distance between a fit's points, in codes. SOURCE: tasks/657's
/// replay of the 653 record: at 12, no triple of 12 000 was without a
/// vertex and the vertex lay within 0.8 codes of the least in nine of ten
/// fits; 12 is also the reach of the measured scan.
pub(crate) const SPACING: u16 = 12;

/// The fits one search may take. A fit without a vertex moves one spacing
/// towards its lower readings, so a start `d` codes from the least needs
/// at most `d / SPACING` rounded up, plus one, fits on a parabola; the
/// vendor's scan reaches 59 codes from its start (a step of 10 and 49
/// points more), which takes 6.
pub(crate) const FIT_LIMIT: u8 = 6;

/// The vendor's reach from its start, in codes.
const VENDOR_REACH: u16 = 59;

const _: () = {
    // The moves of all fits but the last reach the vendor's reach, and one
    // move fewer does not.
    let moves = FIT_LIMIT as u16 - 1;
    if moves * SPACING < VENDOR_REACH || (moves - 1) * SPACING >= VENDOR_REACH {
        panic!("the fit limit is not the vendor's reach in spacings, plus one");
    }
};

/// The highest code of a DCO component's field.
const FIELD_MAX: u16 = crate::tx::dc_offset::MAX_DCO;

/// The centres whose three points lie in the field.
const LOWEST_CENTRE: u16 = SPACING;
const HIGHEST_CENTRE: u16 = {
    if FIELD_MAX < 2 * SPACING {
        panic!("the field holds no three points");
    }
    FIELD_MAX - SPACING
};

/// The measurements one search may take, at most: three a fit. A move of
/// one spacing measures one code; only a move the field's edge shortened
/// measures up to three.
#[cfg(test)]
pub(crate) const MEASUREMENT_LIMIT: u8 = 3 * FIT_LIMIT;

const TWO: NonZeroU32 = match NonZeroU32::new(2) {
    Some(two) => two,
    None => panic!("two is not zero"),
};

/// What a search answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Vertex {
    /// A fit's vertex lay within its points: its code, rounded to the
    /// nearest, a half away from the fit's centre.
    Found { code: u16 },
    /// No fit had a vertex within its points: three equal readings, a
    /// move the field's edge refused, or [`FIT_LIMIT`] fits spent. The
    /// code of the least reading measured, the first measured of equals.
    Missed { code: u16 },
}

impl Vertex {
    /// The code to keep, found or not.
    pub(crate) const fn code(self) -> u16 {
        match self {
            Self::Found { code } | Self::Missed { code } => code,
        }
    }
}

/// A search's answer with what it took.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Searched {
    pub(crate) vertex: Vertex,
    /// The fits taken, 1 to [`FIT_LIMIT`].
    pub(crate) fits: u8,
    /// The codes measured, 3 to [`MEASUREMENT_LIMIT`].
    pub(crate) measurements: u8,
}

/// One code and its reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Point {
    code: u16,
    reading: u16,
}

/// What three readings at `centre - SPACING`, `centre` and
/// `centre + SPACING` say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fit {
    /// The vertex lies within the points: its code.
    Vertex(u16),
    /// No vertex within the points: the outer point of the lower reading,
    /// where the next fit centres.
    Toward(u16),
    /// No direction: the outer readings equal and the centre not below
    /// them.
    Flat,
}

/// The fit through `low`, `centre` and `high`, a spacing apart.
///
/// With the readings y₋, y₀, y₊ the curvature is D = y₋ + y₊ − 2·y₀; for
/// D > 0 the vertex lies `SPACING`·(y₋ − y₊) / (2·D) from the centre.
fn fit(low: Point, centre: Point, high: Point) -> Fit {
    let (below, middle, above) = (
        i32::from(low.reading),
        i32::from(centre.reading),
        i32::from(high.reading),
    );
    let toward_lower = || {
        if below < above {
            Fit::Toward(low.code)
        } else if above < below {
            Fit::Toward(high.code)
        } else {
            Fit::Flat
        }
    };
    // Three readings of 16 bits: neither sum nor product leaves 32 bits;
    // `None` cannot come and would answer as no direction.
    let Some(curvature) = below
        .checked_add(above)
        .and_then(|outer| outer.checked_sub(middle.checked_mul(2)?))
    else {
        return Fit::Flat;
    };
    let Some(denominator) = u32::try_from(curvature)
        .ok()
        .and_then(|curvature| curvature.checked_mul(2))
        .and_then(NonZeroU32::new)
    else {
        // Not convex: the vertex, if any, is a maximum.
        return toward_lower();
    };
    let Some(numerator) = below
        .checked_sub(above)
        .and_then(|slope| slope.checked_mul(i32::from(SPACING)))
    else {
        return Fit::Flat;
    };
    let magnitude = numerator.unsigned_abs();
    let Some(reach) = denominator.get().checked_mul(u32::from(SPACING)) else {
        return Fit::Flat;
    };
    if magnitude > reach {
        return toward_lower();
    }
    // The offset rounded to the nearest code, a half away from the
    // centre: (2·|n| + d) / (2·d), within one spacing since |n| ≤ s·d.
    let Some(doubled) = denominator.checked_mul(TWO) else {
        return Fit::Flat;
    };
    let Some(rounded) = magnitude
        .checked_mul(2)
        .and_then(|twice| twice.checked_add(denominator.get()))
        .map(|sum| sum / doubled)
    else {
        return Fit::Flat;
    };
    let Ok(offset) = u16::try_from(rounded) else {
        return Fit::Flat;
    };
    let code = if numerator > 0 {
        centre.code.saturating_add(offset)
    } else {
        centre.code.saturating_sub(offset)
    };
    Fit::Vertex(code)
}

/// The search of one DCO component's code from `start`: three readings
/// around it, a spacing apart, then a fit; a fit without a vertex within
/// its points moves its centre to its lower outer point and measures the
/// one code the move adds. `measure` forces a code and answers its
/// reading; its error ends the search, the codes measured before it
/// forgotten.
///
/// A start too near the field's edge for three points is moved in; the
/// points stay within `0..=FIELD_MAX`.
///
/// # Errors
///
/// The first error of `measure`.
pub(crate) fn search<E>(
    start: u16,
    measure: impl FnMut(u16) -> Result<u16, E>,
) -> Result<Searched, E> {
    let mut meter = Meter {
        measure,
        measurements: 0,
    };
    let mut centre = start.clamp(LOWEST_CENTRE, HIGHEST_CENTRE);
    // The centre lies within `LOWEST_CENTRE..=HIGHEST_CENTRE`: neither
    // point leaves the field.
    let mut low = meter.take(centre.saturating_sub(SPACING))?;
    let mut middle = meter.take(centre)?;
    let mut high = meter.take(centre.saturating_add(SPACING))?;
    let mut least = [low, high].into_iter().fold(middle, |least, point| {
        if point.reading < least.reading {
            point
        } else {
            least
        }
    });
    let mut fits = 0_u8;
    let missed = loop {
        fits = fits.saturating_add(1);
        let next = match fit(low, middle, high) {
            Fit::Vertex(code) => {
                return Ok(Searched {
                    vertex: Vertex::Found { code },
                    fits,
                    measurements: meter.measurements,
                });
            }
            Fit::Flat => break least,
            Fit::Toward(code) => code.clamp(LOWEST_CENTRE, HIGHEST_CENTRE),
        };
        if fits >= FIT_LIMIT || next == centre {
            break least;
        }
        // A move of one spacing keeps two of the three points; a centre
        // the edge moved by less measures what it does not hold.
        let held = [low, middle, high];
        let mut moved = [low, middle, high];
        for (place, code) in moved.iter_mut().zip([
            next.saturating_sub(SPACING),
            next,
            next.saturating_add(SPACING),
        ]) {
            *place = match held.iter().find(|point| point.code == code) {
                Some(point) => *point,
                None => {
                    let point = meter.take(code)?;
                    if point.reading < least.reading {
                        least = point;
                    }
                    point
                }
            };
        }
        [low, middle, high] = moved;
        centre = next;
    };
    Ok(Searched {
        vertex: Vertex::Missed { code: missed.code },
        fits,
        measurements: meter.measurements,
    })
}

/// The caller's measurement and how many codes it measured.
struct Meter<F> {
    measure: F,
    measurements: u8,
}

impl<E, F: FnMut(u16) -> Result<u16, E>> Meter<F> {
    fn take(&mut self, code: u16) -> Result<Point, E> {
        self.measurements = self.measurements.saturating_add(1);
        (self.measure)(code).map(|reading| Point { code, reading })
    }
}

#[cfg(test)]
mod tests;
