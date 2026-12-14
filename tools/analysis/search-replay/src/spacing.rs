//! How a parabola's vertex behaves over a measured curve, for the choice of
//! its points: the vertex's error against the number of points and their
//! spacing, the share of fits that find no vertex, and how many fits a
//! start far from the least needs before the vertex lies inside the points.
//!
//! The curves are a record's: each component's measured points (the dense
//! scan's and the search's), answered as [`Lookup`] answers, with noise
//! added to each reading. The truth is the vertex of the parabola fitted to
//! the dense scan alone. A registration's record ([`registration`]) has no
//! dense scan: its curves are its searches' own points, its starts are the
//! ones it recorded, and its truth is the vendor's result.

use std::collections::BTreeMap;

use crate::parabola::{NoVertex, Points, vertex};
use crate::replay::{Curve, Lookup};
use crate::{Component, Measure, Reading, Word};

/// One measured curve: its start, its least (tenths of a code) and the
/// two components' curves the lookup answers from.
pub struct Measured {
    pub component: Component,
    pub start: u16,
    pub least: i64,
    pub curves: [Curve; 2],
}

/// What one fit at a centre gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fit {
    /// The vertex, in tenths of a code.
    Vertex(i64),
    NotConvex,
    Outside,
}

/// A fit of `points` at `spacing` around `centre` on `measured`'s curve,
/// read through `lookup`; and the least reading's code among its points.
pub fn fit_at(
    lookup: &mut Lookup<'_>,
    measured: &Measured,
    centre: u16,
    spacing: u16,
    points: Points,
) -> (Fit, u16) {
    let offsets: &[i32] = match points {
        Points::Three => &[-1, 0, 1],
        Points::Five => &[-2, -1, 0, 1, 2],
    };
    let mut readings = Vec::new();
    let mut least = (u16::MAX, centre);
    for &offset in offsets {
        let code = i32::from(centre).saturating_add(offset.saturating_mul(i32::from(spacing)));
        let code = u16::try_from(code.max(0)).unwrap_or(u16::MAX);
        let word: Word = measured.component.with([measured.start; 2], code);
        let reading = lookup.measure(measured.component, word);
        least = least.min((reading, code));
        readings.push((offset, i64::from(reading)));
    }
    let fit = match vertex(&readings, points) {
        // Hundredths of a spacing to tenths of a code, rounded.
        Ok(units) => Fit::Vertex(
            i64::from(centre).saturating_mul(10).saturating_add(
                units
                    .saturating_mul(i64::from(spacing))
                    .saturating_add(5)
                    .div_euclid(10),
            ),
        ),
        Err(NoVertex::NotConvex | NoVertex::Unread) => Fit::NotConvex,
        Err(NoVertex::Outside) => Fit::Outside,
    };
    (fit, least.1)
}

/// The fits of `runs` runs of one fit from each curve's start: the
/// vertex's errors from the least (tenths), the fits without a vertex of
/// each kind, and the share of readings the model answered (per mille).
pub fn errors(
    curves: &[Measured],
    spacing: u16,
    points: Points,
    noise: Reading,
    runs: u32,
) -> (Vec<i64>, usize, usize, u64) {
    let mut errors = Vec::new();
    let (mut not_convex, mut outside) = (0, 0);
    let (mut modelled, mut readings) = (0_u64, 0_u64);
    for (index, measured) in curves.iter().enumerate() {
        for run in 0..runs {
            let seed = u64::from(run)
                .wrapping_add(1)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ u64::try_from(index).unwrap_or_default();
            let mut lookup = Lookup::new(&measured.curves, noise, seed);
            match fit_at(&mut lookup, measured, measured.start, spacing, points).0 {
                Fit::Vertex(found) => errors.push(
                    found
                        .abs_diff(measured.least)
                        .try_into()
                        .unwrap_or(i64::MAX),
                ),
                Fit::NotConvex => not_convex = usize::saturating_add(not_convex, 1),
                Fit::Outside => outside = usize::saturating_add(outside, 1),
            }
            modelled = modelled.saturating_add(u64::from(lookup.modelled));
            readings = readings.saturating_add(match points {
                Points::Three => 3,
                Points::Five => 5,
            });
        }
    }
    let share = modelled
        .saturating_mul(1000)
        .checked_div(readings)
        .unwrap_or_default();
    (errors, not_convex, outside, share)
}

/// Where a far start begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// This many codes from each curve's least.
    Away(i32),
    /// At the start each curve recorded.
    Recorded,
}

/// What the far starts gave: the counts of fits that found a vertex, the
/// runs that found none within the bound, each found vertex's error from
/// the least (tenths), and the share of readings the model answered (per
/// mille).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Far {
    pub needed: BTreeMap<u32, usize>,
    pub failed: usize,
    pub errors: Vec<i64>,
    pub modelled: u64,
}

/// The fits a start at `start` needs on each curve, each fit without a
/// vertex moving the centre to its least reading, at most `bound` fits.
pub fn far_start(
    curves: &[Measured],
    start: Start,
    spacing: u16,
    points: Points,
    noise: Reading,
    runs: u32,
    bound: u32,
) -> Far {
    let mut needed: BTreeMap<u32, usize> = BTreeMap::new();
    let mut failed = 0;
    let mut found_errors = Vec::new();
    let (mut modelled, mut readings) = (0_u64, 0_u64);
    for (index, measured) in curves.iter().enumerate() {
        let least = i32::try_from(measured.least.div_euclid(10)).unwrap_or(0);
        for run in 0..runs {
            let seed = u64::from(run)
                .wrapping_add(7)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ u64::try_from(index).unwrap_or_default();
            let mut lookup = Lookup::new(&measured.curves, noise, seed);
            let mut centre = match start {
                Start::Away(distance) => {
                    u16::try_from(least.saturating_add(distance).max(0)).unwrap_or(0)
                }
                Start::Recorded => measured.start,
            };
            let mut found = None;
            for fits in 1..=bound {
                let (fit, lowest) = fit_at(&mut lookup, measured, centre, spacing, points);
                readings = readings.saturating_add(match points {
                    Points::Three => 3,
                    Points::Five => 5,
                });
                if let Fit::Vertex(vertex) = fit {
                    found = Some(fits);
                    found_errors.push(
                        vertex
                            .abs_diff(measured.least)
                            .try_into()
                            .unwrap_or(i64::MAX),
                    );
                    break;
                }
                centre = lowest;
            }
            modelled = modelled.saturating_add(u64::from(lookup.modelled));
            match found {
                Some(fits) => {
                    let count = needed.entry(fits).or_default();
                    *count = count.saturating_add(1);
                }
                None => failed = usize::saturating_add(failed, 1),
            }
        }
    }
    let share = modelled
        .saturating_mul(1000)
        .checked_div(readings)
        .unwrap_or_default();
    Far {
        needed,
        failed,
        errors: found_errors,
        modelled: share,
    }
}

#[cfg(test)]
mod tests;

/// The measured curves of a record: each scan's two components, the dense
/// scan of the same pass and row among their points.
pub fn measured(scans: &[crate::record::Scan], dense: &[crate::dense::Row]) -> Vec<Measured> {
    let mut found = Vec::new();
    for scan in scans {
        let Some(row) = dense
            .iter()
            .find(|row| (row.pass, row.row) == (scan.pass, scan.row))
        else {
            continue;
        };
        let Some(start) = scan.start() else { continue };
        let curve = |component: Component| {
            let mut points = scan.of(component).to_vec();
            points.extend_from_slice(row.of(component));
            Curve::of(&points)
        };
        for component in Component::BOTH {
            let Some(least) = Curve::of(row.of(component)).least_tenths() else {
                continue;
            };
            found.push(Measured {
                component,
                start: component.of(start),
                least,
                curves: [curve(Component::First), curve(Component::Second)],
            });
        }
    }
    found
}

/// Tenths as `units.tenth`.
fn tenths(value: i64) -> String {
    format!("{}.{}", value.div_euclid(10), value.rem_euclid(10))
}

/// The tables of `curves` with readings carrying `noise`.
pub fn report(curves: &[Measured], noise: Reading, runs: u32) -> String {
    let mut out = format!(
        "{} curves, {runs} runs each, noise {} a reading\n\none fit from the start: \
         points, spacing: vertex error in codes median / 90 % / max; no vertex: not convex %, \
         outside the points %; readings the model answered per mille\n",
        curves.len(),
        noise.get()
    );
    for points in [Points::Three, Points::Five] {
        for spacing in 4..=12 {
            let (mut errors, not_convex, outside, modelled) =
                errors(curves, spacing, points, noise, runs);
            errors.sort_unstable();
            let total = errors
                .len()
                .saturating_add(not_convex)
                .saturating_add(outside);
            let at = |share: usize| {
                errors
                    .get(errors.len().saturating_mul(share) / 100)
                    .or(errors.last())
                    .copied()
                    .unwrap_or_default()
            };
            let percent = |count: usize| {
                count
                    .saturating_mul(1000)
                    .checked_div(total)
                    .map_or_else(String::new, |per_mille| {
                        tenths(i64::try_from(per_mille).unwrap_or(0))
                    })
            };
            out.push_str(&format!(
                "{}, {spacing}: {} / {} / {}; {} %, {} %; {modelled}\n",
                points.count(),
                tenths(at(50)),
                tenths(at(90)),
                tenths(errors.last().copied().unwrap_or_default()),
                percent(not_convex),
                percent(outside),
            ));
        }
    }
    out.push_str(
        "\na start far from the least, three points, at most 8 fits, each fit without a vertex \
         moving to its least reading: spacing, distance in codes: fits needed (count of runs), \
         runs without a vertex; readings the model answered per mille\n",
    );
    for spacing in [4, 8, 12] {
        for distance in [-40, -24, -16, -8, 8, 16, 24, 40] {
            let Far {
                needed,
                failed,
                modelled,
                ..
            } = far_start(
                curves,
                Start::Away(distance),
                spacing,
                Points::Three,
                noise,
                runs,
                8,
            );
            let needed: Vec<String> = needed
                .iter()
                .map(|(fits, count)| format!("{fits} ({count})"))
                .collect();
            out.push_str(&format!(
                "{spacing}, {distance}: {}; {failed}; {modelled}\n",
                needed.join(", ")
            ));
        }
    }
    out
}

/// The curves of a registration's record: each scan's two components, its
/// own points the curve, its recorded start, and the vendor's result as the
/// least; and the scans the step scan does not replay, left out.
pub fn registration(scans: &[crate::record::Scan]) -> (Vec<Measured>, usize) {
    let mut found = Vec::new();
    let mut left = 0_usize;
    for scan in scans {
        let (Some(start), Ok(result)) = (scan.start(), crate::replay::check(scan)) else {
            left = left.saturating_add(1);
            continue;
        };
        let curves = [
            Curve::of(scan.of(Component::First)),
            Curve::of(scan.of(Component::Second)),
        ];
        for component in Component::BOTH {
            found.push(Measured {
                component,
                start: component.of(start),
                least: i64::from(component.of(result)).saturating_mul(10),
                curves: curves.clone(),
            });
        }
    }
    (found, left)
}

/// The tables of a registration's `curves` with readings carrying `noise`:
/// how far each recorded start lies from the vendor's result, and the far
/// start from the recorded start.
pub fn registration_report(curves: &[Measured], left: usize, noise: Reading, runs: u32) -> String {
    let mut away: BTreeMap<u64, usize> = BTreeMap::new();
    for measured in curves {
        let distance = (i64::from(measured.start).saturating_mul(10))
            .abs_diff(measured.least)
            .checked_div(10)
            .unwrap_or_default();
        let count = away.entry(distance).or_default();
        *count = count.saturating_add(1);
    }
    let away: Vec<String> = away
        .iter()
        .map(|(codes, count)| format!("{codes} ({count})"))
        .collect();
    let mut out = format!(
        "{} curves, {left} scans the step scan does not replay left out, {runs} runs each, noise \
         {} a reading\n\nthe recorded start from the vendor's result, codes (curves): {}\n\n\
         from the recorded start, three points, at most 8 fits, each fit without a vertex moving \
         to its least reading: spacing: fits needed (count of runs); runs without a vertex; vertex \
         from the vendor's result in codes median / 90 % / max; readings the model answered per \
         mille\n",
        curves.len(),
        noise.get(),
        away.join(", ")
    );
    for spacing in [4, 8, 12] {
        let Far {
            needed,
            failed,
            mut errors,
            modelled,
        } = far_start(
            curves,
            Start::Recorded,
            spacing,
            Points::Three,
            noise,
            runs,
            8,
        );
        errors.sort_unstable();
        let at = |share: usize| {
            errors
                .get(errors.len().saturating_mul(share) / 100)
                .or(errors.last())
                .copied()
                .unwrap_or_default()
        };
        let needed: Vec<String> = needed
            .iter()
            .map(|(fits, count)| format!("{fits} ({count})"))
            .collect();
        out.push_str(&format!(
            "{spacing}: {}; {failed}; {} / {} / {}; {modelled}\n",
            needed.join(", "),
            tenths(at(50)),
            tenths(at(90)),
            tenths(errors.last().copied().unwrap_or_default()),
        ));
    }
    out
}
