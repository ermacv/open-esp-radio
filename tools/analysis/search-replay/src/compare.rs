//! Every search over every curve, many times: how many measurements each
//! takes and how far its word lies from the reference's and from the
//! curve's least word.

use crate::synthetic::Bowl;
use crate::{Counted, Reading, Search, Word, parabola};

/// Where a search starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// From the middle of the codes, as a first pass.
    Cold,
    /// From the last pass's result: the least word moved by up to `drift`
    /// codes each way in each component.
    Warm { drift: u16 },
}

/// The middle of the codes, a cold start.
pub const MIDDLE: Word = [256, 256];

/// One curve: its least word, rise (quarters per squared code) and noise.
#[derive(Clone, Copy, Debug)]
pub struct Curve {
    pub least: Word,
    pub rise: u32,
    pub noise: Reading,
}

/// What one search did over one curve and its runs.
#[derive(Clone, Debug)]
pub struct Row {
    pub curve: Curve,
    pub search: Search,
    pub start: Start,
    /// Measurements per run: the least, the median and the most.
    pub measurements: [u32; 3],
    /// The distance from the reference's word without noise, the greater
    /// component's: the median and the most over the runs.
    pub from_reference: [u16; 2],
    /// The distance from the curve's least word, as above.
    pub from_least: [u16; 2],
}

/// The step scan's reach each way: its first step and fifty points.
pub const STEP_REACH: u16 = 60;
/// A warm golden search's reach each way.
pub const WARM_REACH: u16 = 8;

/// The searches compared from `start`: a cold golden search over the step
/// scan's reach, a warm one over [`WARM_REACH`].
pub const fn searches(start: Start) -> [Search; 4] {
    let reach = match start {
        Start::Cold => STEP_REACH,
        Start::Warm { .. } => WARM_REACH,
    };
    [
        Search::Step,
        Search::Parabola {
            points: parabola::Points::Three,
        },
        Search::Parabola {
            points: parabola::Points::Five,
        },
        Search::Golden { reach },
    ]
}

/// `runs` runs of `search` from `start` over `curve`.
pub fn row(curve: Curve, search: Search, start: Start, runs: u32) -> Row {
    let reference = Search::Step.run(&mut Bowl::exact(curve.least, curve.rise), MIDDLE);
    let mut measurements = Vec::new();
    let mut from_reference = Vec::new();
    let mut from_least = Vec::new();
    for run in 0..runs {
        let seed = u64::from(run)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(1);
        let from = match start {
            Start::Cold => MIDDLE,
            Start::Warm { drift } => drifted(curve.least, drift, seed),
        };
        let mut bowl = Bowl::noisy(curve.least, curve.rise, curve.noise, seed);
        let mut counted = Counted::new(&mut bowl);
        let found = search.run(&mut counted, from);
        measurements.push(counted.measurements);
        from_reference.push(distance(found, reference));
        from_least.push(distance(found, curve.least));
    }
    Row {
        curve,
        search,
        start,
        measurements: spread(&mut measurements),
        from_reference: median_and_most(&mut from_reference),
        from_least: median_and_most(&mut from_least),
    }
}

/// The greater component's distance between two words.
fn distance(a: Word, b: Word) -> u16 {
    let [a_first, a_second] = a;
    let [b_first, b_second] = b;
    a_first.abs_diff(b_first).max(a_second.abs_diff(b_second))
}

/// `least` moved by up to `drift` each way in each component, from `seed`.
fn drifted(least: Word, drift: u16, seed: u64) -> Word {
    let span = u64::from(drift).saturating_mul(2).saturating_add(1);
    let offset = |shift: u32| {
        let step = (seed >> shift).checked_rem(span).unwrap_or_default();
        i64::try_from(step)
            .unwrap_or_default()
            .saturating_sub(i64::from(drift))
    };
    let [first, second] = least;
    let moved =
        |code: u16, by: i64| u16::try_from(i64::from(code).saturating_add(by)).unwrap_or(code);
    [moved(first, offset(7)), moved(second, offset(29))]
}

/// The least, the median and the most of `values`.
fn spread(values: &mut [u32]) -> [u32; 3] {
    values.sort_unstable();
    let at = |index: usize| values.get(index).copied().unwrap_or_default();
    [
        at(0),
        at(values.len() / 2),
        at(values.len().saturating_sub(1)),
    ]
}

/// The median and the most of `values`.
fn median_and_most(values: &mut [u16]) -> [u16; 2] {
    values.sort_unstable();
    let at = |index: usize| values.get(index).copied().unwrap_or_default();
    [at(values.len() / 2), at(values.len().saturating_sub(1))]
}

/// The table of `rows`, one line each, tab-separated.
pub fn render(rows: &[Row]) -> String {
    let mut out = String::from(
        "least\trise/4\tnoise\tsearch\tstart\tmeasurements min/median/max\tfrom reference median/max\tfrom least median/max\n",
    );
    for row in rows {
        let [least_first, least_second] = row.curve.least;
        let search = match row.search {
            Search::Step => "step".to_owned(),
            Search::Parabola {
                points: parabola::Points::Three,
            } => "parabola 3".to_owned(),
            Search::Parabola {
                points: parabola::Points::Five,
            } => "parabola 5".to_owned(),
            Search::Golden { reach } => format!("golden {reach}"),
        };
        let start = match row.start {
            Start::Cold => "cold".to_owned(),
            Start::Warm { drift } => format!("warm {drift}"),
        };
        let [low, median, high] = row.measurements;
        let [reference_median, reference_most] = row.from_reference;
        let [least_median, least_most] = row.from_least;
        out.push_str(&format!(
            "{least_first},{least_second}\t{}\t{}\t{search}\t{start}\t{low}/{median}/{high}\t{reference_median}/{reference_most}\t{least_median}/{least_most}\n",
            row.curve.rise,
            row.curve.noise.get(),
        ));
    }
    out
}

#[cfg(test)]
mod tests;
