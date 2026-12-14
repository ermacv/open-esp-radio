//! A board's dense scan: every code near a search's start measured, and the
//! leakage left after each candidate's code, read from the record.
//!
//! - [`rows`]: a record's dense points (`tx_dense`) by pass, row and
//!   component, and its leakage readings (`tx_leak`) by candidate.
//! - [`deviation`]: a fitted curve against the measured one, by their
//!   greatest difference.
//! - [`Model`]: a parabola, a V and a hyperbola fitted to a measured curve
//!   by least squares, their vertex on a grid of tenths of a code, for
//!   comparison.
//! - [`leakage`]: each candidate's mean leakage.
//!
//! Readings are in tenths here: a mean of two readings is a half.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::record::Refusal;
use crate::replay::Curve;
use crate::{Code, Component};

/// One row of a pass: its dense points by component, and its leakage
/// readings, each a candidate and a reading.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Row {
    pub pass: u32,
    pub row: u32,
    pub dense: [Vec<(u16, u16)>; 2],
    pub leaks: Vec<(u8, u16)>,
}

impl Row {
    /// `component`'s dense points.
    pub fn of(&self, component: Component) -> &[(u16, u16)] {
        let [first, second] = &self.dense;
        match component {
            Component::First => first,
            Component::Second => second,
        }
    }
}

#[derive(Deserialize)]
struct Pass {
    pass: u32,
    dropped: u32,
    points: Vec<Point>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Point {
    TxRow {
        row: u32,
    },
    TxDense {
        component: u8,
        code: u16,
        sar: u16,
    },
    TxLeak {
        candidate: u8,
        sar: u16,
    },
    #[serde(other)]
    Other,
}

/// The rows of the record `json`, in its order.
///
/// # Errors
///
/// [`Refusal`]: not the record's JSON, a pass that lost points, a point
/// outside a row, or a component other than two.
pub fn rows(json: &[u8]) -> Result<Vec<Row>, Refusal> {
    let passes: Vec<Pass> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    let mut rows = Vec::new();
    for pass in passes {
        if pass.dropped != 0 {
            return Err(Refusal::Dropped {
                pass: pass.pass,
                dropped: pass.dropped,
            });
        }
        let mut current: Option<Row> = None;
        for point in pass.points {
            match point {
                Point::TxRow { row } => {
                    rows.extend(current.take());
                    current = Some(Row {
                        pass: pass.pass,
                        row,
                        ..Row::default()
                    });
                }
                Point::TxDense {
                    component,
                    code,
                    sar,
                } => {
                    let row = current
                        .as_mut()
                        .ok_or(Refusal::Rowless { pass: pass.pass })?;
                    let [first, second] = &mut row.dense;
                    match component {
                        0 => first.push((code, sar)),
                        1 => second.push((code, sar)),
                        _ => {
                            return Err(Refusal::Component {
                                pass: pass.pass,
                                component,
                            });
                        }
                    }
                }
                Point::TxLeak { candidate, sar } => current
                    .as_mut()
                    .ok_or(Refusal::Rowless { pass: pass.pass })?
                    .leaks
                    .push((candidate, sar)),
                Point::Other => {}
            }
        }
        rows.extend(current);
    }
    Ok(rows)
}

/// The mean reading at each code of `points`, in tenths, rounded.
pub fn means(points: &[(u16, u16)]) -> BTreeMap<u16, i64> {
    let mut sums: BTreeMap<u16, (i64, i64)> = BTreeMap::new();
    for &(code, sar) in points {
        let (total, count) = sums.entry(code).or_default();
        *total = total.saturating_add(i64::from(sar));
        *count = count.saturating_add(1);
    }
    sums.into_iter()
        .filter_map(|(code, (total, count))| {
            let tenths = total
                .checked_mul(20)?
                .checked_add(count)?
                .checked_div(count.checked_mul(2)?)?;
            Some((code, tenths))
        })
        .collect()
}

/// The greatest difference, in tenths, between `fit`'s parabola and the
/// `measured` means (tenths), over the measured codes; none without a fit.
pub fn deviation(fit: &Curve, measured: &BTreeMap<u16, i64>) -> Option<i64> {
    measured
        .iter()
        .map(|(&code, &mean)| Some(fit.fitted_tenths(Code::new(code))?.abs_diff(mean)))
        .collect::<Option<Vec<u64>>>()?
        .into_iter()
        .max()
        .and_then(|greatest| i64::try_from(greatest).ok())
}

/// A curve's form, fitted with a scale and an offset by least squares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Model {
    /// `(x - c)^2`.
    Parabola,
    /// `|x - c|`.
    V,
    /// `sqrt(r^2 + (x - c)^2)`, with `r` from half a code to 120 codes.
    Hyperbola,
}

impl Model {
    pub const ALL: [Self; 3] = [Self::Parabola, Self::V, Self::Hyperbola];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Parabola => "parabola",
            Self::V => "V",
            Self::Hyperbola => "hyperbola",
        }
    }

    /// The radii tried, in tenths of a code.
    fn radii(self) -> Vec<i64> {
        match self {
            Self::Hyperbola => (1..=240).map(|half: i64| half.saturating_mul(5)).collect(),
            Self::Parabola | Self::V => vec![0],
        }
    }

    /// The form's value at `x` tenths from the vertex, for radius `r`
    /// tenths.
    fn basis(self, x: i64, r: i64) -> i64 {
        match self {
            Self::Parabola => x.saturating_mul(x),
            Self::V => x.saturating_abs(),
            Self::Hyperbola => {
                let square = r.saturating_mul(r).saturating_add(x.saturating_mul(x));
                u64::try_from(square)
                    .ok()
                    .and_then(|square| i64::try_from(square.isqrt()).ok())
                    .unwrap_or(i64::MAX)
            }
        }
    }

    /// The fit with the least squared error over the vertex's grid (tenths
    /// across the measured codes) and the radii: its greatest deviation
    /// from `measured` (tenths) in tenths; none for fewer than three codes.
    pub fn fit(self, measured: &BTreeMap<u16, i64>) -> Option<i64> {
        let codes: Vec<(i64, i64)> = measured
            .iter()
            .map(|(&code, &mean)| (i64::from(code).saturating_mul(10), mean))
            .collect();
        if codes.len() < 3 {
            return None;
        }
        let (low, high) = (codes.first()?.0, codes.last()?.0);
        let mut best: Option<(i128, i64)> = None;
        for vertex in low..=high {
            for r in self.radii() {
                let basis: Vec<(i128, i128)> = codes
                    .iter()
                    .map(|&(x, y)| {
                        (
                            i128::from(self.basis(x.saturating_sub(vertex), r)),
                            i128::from(y),
                        )
                    })
                    .collect();
                let Some(found) = least_squares(&basis) else {
                    continue;
                };
                if best.is_none_or(|(error, _)| found.0 < error) {
                    best = Some(found);
                }
            }
        }
        best.map(|(_, greatest)| greatest)
    }
}

/// The least-squares line `y = s b + o` through `points` (b, y): its squared
/// error (scaled by the system's determinant squared, to compare fits of one
/// curve) and its greatest deviation, rounded to tenths.
fn least_squares(points: &[(i128, i128)]) -> Option<(i128, i64)> {
    let n = i128::try_from(points.len()).ok()?;
    let (mut sb, mut sy, mut sbb, mut sby) = (0_i128, 0_i128, 0_i128, 0_i128);
    for &(b, y) in points {
        sb = sb.checked_add(b)?;
        sy = sy.checked_add(y)?;
        sbb = sbb.checked_add(b.checked_mul(b)?)?;
        sby = sby.checked_add(b.checked_mul(y)?)?;
    }
    let d = n.checked_mul(sbb)?.checked_sub(sb.checked_mul(sb)?)?;
    if d == 0 {
        return None;
    }
    let s = n.checked_mul(sby)?.checked_sub(sb.checked_mul(sy)?)?;
    let o = sy.checked_mul(sbb)?.checked_sub(sb.checked_mul(sby)?)?;
    let mut error = 0_i128;
    let mut greatest = 0_i128;
    for &(b, y) in points {
        let residual = y
            .checked_mul(d)?
            .checked_sub(s.checked_mul(b)?.checked_add(o)?)?;
        error = error.checked_add(residual.checked_mul(residual)?.checked_div(d.abs())?)?;
        greatest = greatest.max(residual.abs());
    }
    let greatest = greatest
        .checked_mul(2)?
        .checked_add(d.abs())?
        .checked_div(d.abs().checked_mul(2)?)?;
    Some((error.checked_div(d.abs())?, i64::try_from(greatest).ok()?))
}

/// Each candidate's mean leakage over `rows`, in hundredths, with its
/// count of readings.
pub fn leakage(rows: &[Row]) -> BTreeMap<u8, (i64, i64)> {
    let mut sums: BTreeMap<u8, (i64, i64)> = BTreeMap::new();
    for &(candidate, sar) in rows.iter().flat_map(|row| &row.leaks) {
        let (total, count) = sums.entry(candidate).or_default();
        *total = total.saturating_add(i64::from(sar));
        *count = count.saturating_add(1);
    }
    sums.into_iter()
        .filter_map(|(candidate, (total, count))| {
            let hundredths = total
                .checked_mul(200)?
                .checked_add(count)?
                .checked_div(count.checked_mul(2)?)?;
            Some((candidate, (hundredths, count)))
        })
        .collect()
}

#[cfg(test)]
mod tests;

/// The median and the most of `values`.
fn median_and_most(values: &mut [i64]) -> (i64, i64) {
    values.sort_unstable();
    let at = |index: usize| values.get(index).copied().unwrap_or_default();
    (at(values.len() / 2), at(values.len().saturating_sub(1)))
}

/// Tenths as `units.tenth`.
fn tenths(value: i64) -> String {
    format!("{}.{}", value.div_euclid(10), value.rem_euclid(10))
}

/// The dense scan's tables: the search's outer-point parabola against each
/// measured curve, the three models fitted to it, by row and component,
/// and each candidate's leakage in `leaks`.
pub fn report(scans: &[crate::record::Scan], dense: &[Row], leaks: &[Row]) -> String {
    let mut by_curve: BTreeMap<(u32, u8), Vec<BTreeMap<u16, i64>>> = BTreeMap::new();
    let mut outer: BTreeMap<(u32, u8), Vec<i64>> = BTreeMap::new();
    for row in dense {
        for (index, component) in Component::BOTH.into_iter().enumerate() {
            let measured = means(row.of(component));
            if measured.is_empty() {
                continue;
            }
            let key = (row.row, u8::try_from(index).unwrap_or(u8::MAX));
            if let Some(scan) = scans
                .iter()
                .find(|scan| (scan.pass, scan.row) == (row.pass, row.row))
                && let Some(found) = deviation(&Curve::of(scan.of(component)), &measured)
            {
                outer.entry(key).or_default().push(found);
            }
            by_curve.entry(key).or_default().push(measured);
        }
    }
    let mut out = String::from(
        "the search's parabola (through its own points) against the measured curve, greatest \
         difference in readings: row, component: median / max over passes\n",
    );
    for (&(row, component), found) in &mut outer {
        let (median, most) = median_and_most(found);
        out.push_str(&format!(
            "{row}, {component}: {} / {}\n",
            tenths(median),
            tenths(most)
        ));
    }
    out.push_str(
        "\nmodels fitted to the measured curve, greatest deviation in readings: row, component: \
         per model median / max over passes; the best by squared error is not shown\n",
    );
    for (&(row, component), curves) in &by_curve {
        let mut line = format!("{row}, {component}:");
        for model in Model::ALL {
            let mut found: Vec<i64> = curves.iter().filter_map(|curve| model.fit(curve)).collect();
            let (median, most) = median_and_most(&mut found);
            line.push_str(&format!(
                " {} {} / {};",
                model.name(),
                tenths(median),
                tenths(most)
            ));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("\nleakage left by each candidate's code: candidate, mean reading, readings\n");
    for (candidate, (hundredths, count)) in leakage(leaks) {
        out.push_str(&format!(
            "{candidate}: {}.{:02}, {count}\n",
            hundredths.div_euclid(100),
            hundredths.rem_euclid(100)
        ));
    }
    out
}
