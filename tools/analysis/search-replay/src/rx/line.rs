//! The offset against the code: for each stage, bank and gain, the slope
//! between two rounds of one search whose word moved, the residual of a
//! search's rounds from the line through its first, and the noise of an
//! estimate (two rounds at one word) and of an attempt (the attempts of
//! one estimate about their mean). Slopes are in hundredths of an offset
//! a code; noise and residuals in tenths of an offset.
//!
//! [`Model`] answers a word a search did not record from the round
//! nearest it, moved along the gain's line.

use std::collections::BTreeMap;

use super::{Bank, Observed, Search, Stage, estimates, observed};

/// A gain: its stage, its bank and its index.
pub type Gain = (Stage, Bank, u8);

/// The gain of `search`.
pub const fn gain(search: &Search) -> Gain {
    (search.stage, search.bank, search.index)
}

/// A round the record explains: its place in its search, its word, what
/// it observed, and the attempts it made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub round: usize,
    pub codes: [u16; 2],
    pub observed: Observed,
    pub attempts: usize,
}

/// The rounds of `search` its record explains, in order.
pub fn points(search: &Search) -> Vec<Point> {
    search
        .rounds
        .iter()
        .enumerate()
        .filter_map(|(at, round)| {
            let made = estimates(search.stage, &round.attempts)?;
            Some(Point {
                round: at,
                codes: round.codes,
                observed: observed(search.stage, &made)?,
                attempts: round.attempts.len(),
            })
        })
        .collect()
}

/// What the record says of one gain's line.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Measured {
    /// Each component's slopes, in hundredths.
    pub slopes: [Vec<i64>; 2],
    /// Each round's distance from the line through its search's first
    /// round at the gain's median slope, in tenths, both components.
    pub residuals: Vec<i64>,
    /// Two rounds of one search at one word: the difference of their
    /// offsets, both components.
    pub repeats: Vec<i64>,
    /// Each attempt of an estimate of more than one attempt less the
    /// estimate's mean, in tenths, both components.
    pub attempts: Vec<i64>,
}

/// The median of `values`, sorted in place.
pub fn median(values: &mut [i64]) -> Option<i64> {
    values.sort_unstable();
    values.get(values.len().checked_div(2)?).copied()
}

/// The quartiles of `values`, sorted in place.
pub fn quartiles(values: &mut [i64]) -> Option<[i64; 3]> {
    values.sort_unstable();
    let at = |fourths: usize| {
        values
            .get(values.len().saturating_mul(fourths).checked_div(4)?)
            .copied()
    };
    Some([at(1)?, at(2)?, at(3)?])
}

/// The root of the mean square of `values`, in the same unit.
pub fn rms(values: &[i64]) -> Option<i64> {
    let count = i128::try_from(values.len())
        .ok()
        .filter(|&count| count > 0)?;
    let sum: i128 = values
        .iter()
        .map(|&value| i128::from(value).saturating_mul(i128::from(value)))
        .fold(0, i128::saturating_add);
    i64::try_from(sum.checked_div(count)?.isqrt()).ok()
}

/// Each gain's line, over `searches`.
pub fn measured(searches: &[Search]) -> BTreeMap<Gain, Measured> {
    let mut by_gain: BTreeMap<Gain, Measured> = BTreeMap::new();
    for search in searches {
        let entry = by_gain.entry(gain(search)).or_default();
        let made = points(search);
        for pair in made.windows(2) {
            let [first, second] = pair else {
                continue;
            };
            for (component, slopes) in entry.slopes.iter_mut().enumerate() {
                let (Some(&from), Some(&to)) =
                    (first.codes.get(component), second.codes.get(component))
                else {
                    continue;
                };
                let (Some(&was), Some(&is)) = (
                    first.observed.offset.get(component),
                    second.observed.offset.get(component),
                ) else {
                    continue;
                };
                let moved = i64::from(to).saturating_sub(i64::from(from));
                if let Some(slope) = i64::from(is)
                    .saturating_sub(i64::from(was))
                    .saturating_mul(100)
                    .checked_div(moved)
                {
                    slopes.push(slope);
                }
            }
            if first.codes == second.codes {
                for (was, is) in first.observed.offset.iter().zip(second.observed.offset) {
                    entry
                        .repeats
                        .push(i64::from(is).saturating_sub(i64::from(*was)));
                }
            }
        }
        for round in &search.rounds {
            attempt_spread(search.stage, &round.attempts, &mut entry.attempts);
        }
    }
    for (gain, entry) in &mut by_gain {
        let slope = [0, 1].map(|component| {
            entry
                .slopes
                .get(component)
                .and_then(|slopes| median(&mut slopes.clone()))
        });
        for search in searches.iter().filter(|search| self::gain(search) == *gain) {
            let made = points(search);
            let Some(first) = made.first() else {
                continue;
            };
            for later in made.iter().skip(1) {
                for component in [0, 1] {
                    let Some(slope) = slope.get(component).copied().flatten() else {
                        continue;
                    };
                    let line = along(first, later.codes, component, slope);
                    let Some(&is) = later.observed.offset.get(component) else {
                        continue;
                    };
                    entry.residuals.push(
                        i64::from(is)
                            .saturating_mul(10)
                            .saturating_sub(line)
                            .saturating_abs(),
                    );
                }
            }
        }
    }
    by_gain
}

/// The offset in tenths `component` reads at `codes` on the line through
/// `from` at `slope` hundredths a code.
fn along(from: &Point, codes: [u16; 2], component: usize, slope: i64) -> i64 {
    let at = from.observed.offset.get(component).copied().unwrap_or(0);
    let moved = codes
        .get(component)
        .zip(from.codes.get(component))
        .map_or(0, |(&to, &was)| {
            i64::from(to).saturating_sub(i64::from(was))
        });
    i64::from(at)
        .saturating_mul(10)
        .saturating_add(slope.saturating_mul(moved).checked_div(10).unwrap_or(0))
}

/// The spread of the attempts of each estimate of more than one attempt
/// in a round of `stage`, each attempt less its estimate's mean, in
/// tenths, pushed onto `spread`.
fn attempt_spread(stage: Stage, attempts: &[super::Attempt], spread: &mut Vec<i64>) {
    let Some(made) = estimates(stage, attempts) else {
        return;
    };
    let mut rest = attempts;
    for estimate in made {
        let (these, after) = rest.split_at(estimate.attempts.min(rest.len()));
        rest = after;
        let Some(count) = i64::try_from(these.len()).ok().filter(|&count| count > 1) else {
            continue;
        };
        for component in [0, 1] {
            let value = |attempt: &super::Attempt| {
                i64::from(if component == 0 { attempt.i } else { attempt.q }).saturating_mul(10)
            };
            let mean = these
                .iter()
                .map(value)
                .fold(0, i64::saturating_add)
                .checked_div(count)
                .unwrap_or(0);
            spread.extend(
                these
                    .iter()
                    .map(|attempt| value(attempt).saturating_sub(mean)),
            );
        }
    }
}

/// An answer to a word: the record's, or the model's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    /// The first round the search recorded at this word not yet given.
    Recorded(Point),
    /// A word asked again after every round recorded at it was given: the
    /// last of them, a repeat the record does not hold.
    Repeated(Point),
    /// The nearest recorded round, moved along the gain's line: its
    /// attempts are that round's.
    Modelled(Point),
}

impl Answer {
    pub const fn point(self) -> Point {
        match self {
            Self::Recorded(point) | Self::Repeated(point) | Self::Modelled(point) => point,
        }
    }
}

/// The answers one search gives: its recorded rounds, each once in the
/// record's order, and its gain's slope for a word it did not record.
pub struct Model {
    points: Vec<Point>,
    /// Whether each recorded round was given.
    given: Vec<bool>,
    slope: [Option<i64>; 2],
}

/// The slope a model takes for each component of `gain`: the gain's
/// median, else the median of its stage and bank's gains; none where no
/// round of either moved that component.
pub fn slopes(lines: &BTreeMap<Gain, Measured>, gain: Gain) -> [Option<i64>; 2] {
    let of = |component: usize| {
        let own = lines
            .get(&gain)
            .and_then(|line| line.slopes.get(component))
            .and_then(|slopes| median(&mut slopes.clone()));
        own.or_else(|| {
            let mut pooled: Vec<i64> = lines
                .iter()
                .filter(|((stage, bank, _), _)| (*stage, *bank) == (gain.0, gain.1))
                .filter_map(|(_, line)| line.slopes.get(component))
                .flatten()
                .copied()
                .collect();
            median(&mut pooled)
        })
    };
    [of(0), of(1)]
}

impl Model {
    /// The model of `search` with `slope`: none where no round of it is
    /// explained.
    pub fn new(search: &Search, slope: [Option<i64>; 2]) -> Option<Self> {
        let points = points(search);
        if points.is_empty() {
            return None;
        }
        let given = vec![false; points.len()];
        Some(Self {
            points,
            given,
            slope,
        })
    }

    /// The recorded rounds.
    pub fn recorded(&self) -> &[Point] {
        &self.points
    }

    /// The answer at `codes`: none where it moves a component from the
    /// nearest round that has no slope.
    pub fn answer(&mut self, codes: [u16; 2]) -> Option<Answer> {
        let unused = self
            .points
            .iter()
            .zip(self.given.iter_mut())
            .find(|(point, given)| point.codes == codes && !**given);
        if let Some((point, given)) = unused {
            *given = true;
            return Some(Answer::Recorded(*point));
        }
        if let Some(point) = self.points.iter().rev().find(|point| point.codes == codes) {
            return Some(Answer::Repeated(*point));
        }
        let distance = |point: &&Point| {
            point
                .codes
                .iter()
                .zip(codes)
                .map(|(&was, is)| u32::from(was.abs_diff(is)))
                .fold(0_u32, u32::saturating_add)
        };
        let nearest = self.points.iter().min_by_key(distance)?;
        let mut offset = nearest.observed.offset;
        for (component, value) in offset.iter_mut().enumerate() {
            let moved = nearest.codes.get(component) != codes.get(component);
            let slope = match self.slope.get(component).copied().flatten() {
                Some(slope) => slope,
                None if moved => return None,
                None => 0,
            };
            let tenths = along(nearest, codes, component, slope);
            *value = i32::try_from(tenths.checked_div(10).unwrap_or(0)).unwrap_or(*value);
        }
        Some(Answer::Modelled(Point {
            round: nearest.round,
            codes,
            observed: Observed {
                offset,
                power: nearest.observed.power,
            },
            attempts: nearest.attempts,
        }))
    }
}

#[cfg(test)]
mod tests;
