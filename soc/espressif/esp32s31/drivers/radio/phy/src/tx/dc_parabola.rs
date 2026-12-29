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
//! SOURCE: HW_S31_TX_DC_DENSE_SCAN_20261212: within ±12 codes of the least
//! the detector's reading is a parabola (floor about 1 646, 0.182 a code
//! squared, one reading's noise about 2); the leakage left by the vendor's
//! code and by the parabola's is the same within the noise (1 645.9 against
//! 1 646.4, sd 1.7). The choice of three points twelve codes apart, and of
//! six fits, follows from it: a spacing under the window the curve is a
//! parabola in, and a start at most nine codes from the least
//! (HW_S31_TX_DC_SEARCH_STARTS_20261212). Its neighbours within two read 0.1 to
//! 0.7 above the found code in the mean of a pass's six cells
//! (HW_S31_TX_DC_PARABOLA_NEIGHBOURS_20261226).

use core::num::NonZeroU32;
use oer_ip_espressif_fe_block::power_detector::SarCode;

use crate::tx::dc_offset::{CodeDistance, DcoMove, TransmitDcCode};

/// The distance between a fit's points, in codes. SOURCE: a
/// replay of HW_S31_TX_DC_DENSE_SCAN_20261212: at 12, no triple of 12 000
/// was without a vertex and the vertex lay within 0.8 codes of the least in nine of ten
/// fits; 12 is also the reach of the measured scan.
pub(crate) const SPACING: CodeDistance = CodeDistance::new(12);

/// The fits one search may take. A fit without a vertex moves one spacing
/// towards its lower readings, so a start `d` codes from the least needs
/// at most `d / SPACING` rounded up, plus one, fits on a parabola; the
/// vendor's scan reaches 59 codes from its start (a step of 10 and 49
/// points more), which takes 6.
pub(crate) const FIT_LIMIT: u8 = 6;

/// The vendor's reach from its start, in codes.
const VENDOR_REACH: CodeDistance = CodeDistance::new(59);

const _: () = {
    // The moves of all fits but the last reach the vendor's reach, and one
    // move fewer does not.
    let moves = FIT_LIMIT as u16 - 1;
    if moves * SPACING.get() < VENDOR_REACH.get()
        || (moves - 1) * SPACING.get() >= VENDOR_REACH.get()
    {
        panic!("the fit limit is not the vendor's reach in spacings, plus one");
    }
};

/// The highest code of a DCO component's field.
const FIELD_MAX: TransmitDcCode = TransmitDcCode::clamped(u16::MAX);

/// The centres whose three points lie in the field.
const LOWEST_CENTRE: TransmitDcCode = TransmitDcCode::clamped(SPACING.get());
const HIGHEST_CENTRE: TransmitDcCode = {
    if FIELD_MAX.get() < 2 * SPACING.get() {
        panic!("the field holds no three points");
    }
    TransmitDcCode::clamped(FIELD_MAX.get() - SPACING.get())
};

/// `code` brought into `LOWEST_CENTRE..=HIGHEST_CENTRE`, which the bounds'
/// const items order (`HIGHEST_CENTRE` is `FIELD_MAX - SPACING`, at least
/// `SPACING`).
const fn centred(code: TransmitDcCode) -> TransmitDcCode {
    if code.get() < LOWEST_CENTRE.get() {
        LOWEST_CENTRE
    } else if code.get() > HIGHEST_CENTRE.get() {
        HIGHEST_CENTRE
    } else {
        code
    }
}

const TWO: NonZeroU32 = match NonZeroU32::new(2) {
    Some(two) => two,
    None => panic!("two is not zero"),
};

/// What a search answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Vertex {
    /// A fit's vertex lay within its points: its code, rounded to the
    /// nearest, a half away from the fit's centre.
    Found { code: TransmitDcCode },
    /// No fit had a vertex within its points: three equal readings, a
    /// move the field's edge refused, or [`FIT_LIMIT`] fits spent. The
    /// code of the least reading measured: of equals among the first
    /// three the centre's, then the low point's, and after them the first
    /// measured.
    Missed { code: TransmitDcCode },
}

impl Vertex {
    /// The code to keep, found or not.
    pub(crate) const fn code(self) -> TransmitDcCode {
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
    /// The codes measured, 3 to three a fit.
    pub(crate) measurements: u8,
}

/// One code and its reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Point {
    code: TransmitDcCode,
    reading: SarCode,
}

/// What three readings at `centre - SPACING`, `centre` and
/// `centre + SPACING` say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fit {
    /// The vertex lies within the points: its code.
    Vertex(TransmitDcCode),
    /// No vertex within the points: the outer point of the lower reading,
    /// where the next fit centres.
    Toward(TransmitDcCode),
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
        i32::from(low.reading.get()),
        i32::from(centre.reading.get()),
        i32::from(high.reading.get()),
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
        .and_then(|slope| slope.checked_mul(i32::from(SPACING.get())))
    else {
        return Fit::Flat;
    };
    let magnitude = numerator.unsigned_abs();
    let Some(reach) = denominator.get().checked_mul(u32::from(SPACING.get())) else {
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
    let direction = if numerator > 0 {
        DcoMove::Up
    } else {
        DcoMove::Down
    };
    Fit::Vertex(centre.code.moved(CodeDistance::new(offset), direction))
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
/// Only this loop is made once for each `measure`; the decisions are
/// [`Search`]'s, made once.
///
/// # Errors
///
/// The first error of `measure`.
pub(crate) fn search<E>(
    start: TransmitDcCode,
    mut measure: impl FnMut(TransmitDcCode) -> Result<SarCode, E>,
) -> Result<Searched, E> {
    let mut search = Search::new(start);
    loop {
        match search.step() {
            Step::Measure(asked) => {
                let reading = measure(asked.code)?;
                search.read(asked, reading);
            }
            Step::Done(searched) => return Ok(searched),
        }
    }
}

/// A search between its measurements: the fit it fills and what it has
/// measured so far.
struct Search {
    /// The centre of the fit being filled.
    centre: TransmitDcCode,
    phase: Phase,
    /// The fits taken.
    fits: u8,
    /// The codes measured.
    measurements: u8,
}

/// The points of the fit being filled.
#[derive(Clone, Copy)]
enum Phase {
    /// The first fit: the least reading is chosen once its three points
    /// are in, the centre's first.
    Opening { have: [Option<Point>; 3] },
    /// A later fit: a point the previous fit `held` at the same code is
    /// kept, every other one measured; `least` is the least reading
    /// measured so far, the first measured of equals after the opening.
    Moving {
        held: [Point; 3],
        have: [Option<Point>; 3],
        least: Point,
    },
}

/// What a search asks next.
enum Step {
    /// Measure this code and answer [`Search::read`].
    Measure(Asked),
    /// The search's answer.
    Done(Searched),
}

/// What one fit came to.
enum Filled {
    /// A code to measure, or the search's answer.
    Ask(Step),
    /// The fit moved its centre; the next fit is filled.
    Moved,
}

/// A point of a fit: the low one, the centre, the high one.
type PointPlace = oer_portable_values_bounded::Index<3>;

/// A code the search asked for, at its place in the fit.
#[derive(Clone, Copy)]
struct Asked {
    code: TransmitDcCode,
    place: PointPlace,
}

/// The codes of a fit's three points around `centre`, which lies within
/// `LOWEST_CENTRE..=HIGHEST_CENTRE`: no point leaves the field.
fn codes(centre: TransmitDcCode) -> [TransmitDcCode; 3] {
    [
        centre.moved(SPACING, DcoMove::Down),
        centre,
        centre.moved(SPACING, DcoMove::Up),
    ]
}

impl Search {
    fn new(start: TransmitDcCode) -> Self {
        Self {
            centre: centred(start),
            phase: Phase::Opening { have: [None; 3] },
            fits: 0,
            measurements: 0,
        }
    }

    /// The next code to measure, or the answer once the search ends: a
    /// fit whose points are all in is taken, and a move to the next fit
    /// asks for its first missing point.
    fn step(&mut self) -> Step {
        loop {
            match self.fill() {
                Filled::Ask(step) => return step,
                Filled::Moved => {}
            }
        }
    }

    /// One fit: the next code it needs, its answer, or the move to the next.
    fn fill(&mut self) -> Filled {
        let codes = codes(self.centre);
        let (have, least) = match &mut self.phase {
            Phase::Opening { have } => (have, None),
            Phase::Moving { held, have, least } => {
                // A held point at a code of this fit is kept; the first
                // place still empty after that is measured.
                for place in PointPlace::every() {
                    let code = place.read(&codes);
                    let slot = place.slot(have);
                    if slot.is_none() {
                        match held.iter().find(|point| point.code == code) {
                            Some(point) => *slot = Some(*point),
                            None => return Filled::Ask(Step::Measure(Asked { code, place })),
                        }
                    }
                }
                (have, Some(*least))
            }
        };
        if let Some(place) = PointPlace::every().find(|place| place.read(have).is_none()) {
            let code = place.read(&codes);
            return Filled::Ask(Step::Measure(Asked { code, place }));
        }
        let [Some(low), Some(middle), Some(high)] = *have else {
            // Every place is filled here; a gap answers the centre.
            return Filled::Ask(self.done(Vertex::Missed { code: self.centre }));
        };
        let least = least.unwrap_or_else(|| {
            [low, high].into_iter().fold(middle, |least, point| {
                if point.reading < least.reading {
                    point
                } else {
                    least
                }
            })
        });
        self.fits = self.fits.saturating_add(1);
        let next = match fit(low, middle, high) {
            Fit::Vertex(code) => return Filled::Ask(self.done(Vertex::Found { code })),
            Fit::Flat => return Filled::Ask(self.done(Vertex::Missed { code: least.code })),
            Fit::Toward(code) => centred(code),
        };
        if self.fits >= FIT_LIMIT || next == self.centre {
            return Filled::Ask(self.done(Vertex::Missed { code: least.code }));
        }
        self.centre = next;
        self.phase = Phase::Moving {
            held: [low, middle, high],
            have: [None; 3],
            least,
        };
        Filled::Moved
    }

    /// The reading of the code `asked` named.
    fn read(&mut self, asked: Asked, reading: SarCode) {
        self.measurements = self.measurements.saturating_add(1);
        let point = Point {
            code: asked.code,
            reading,
        };
        let (Phase::Opening { have } | Phase::Moving { have, .. }) = &mut self.phase;
        *asked.place.slot(have) = Some(point);
        if let Phase::Moving { least, .. } = &mut self.phase
            && point.reading < least.reading
        {
            *least = point;
        }
    }

    fn done(&self, vertex: Vertex) -> Step {
        Step::Done(Searched {
            vertex,
            fits: self.fits,
            measurements: self.measurements,
        })
    }
}

#[cfg(test)]
mod tests;
