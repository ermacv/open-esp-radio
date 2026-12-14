//! Every search over a record's scans: the measurements a pass takes,
//! the share the curve's model answered, and how far each search's word
//! lies from the reference's result on that scan and from the least of
//! the fitted curve.
//!
//! Each search runs `runs` times over each scan, its readings carrying
//! the record's own noise ([`replay::noise`]). A cold search starts where
//! the scan started; a warm one at the reference's result on the same row
//! of the pass before, so the first pass has no warm run.

use std::collections::BTreeMap;

use crate::compare::{Start, searches};
use crate::record::Scan;
use crate::replay::{self, Curve, Lookup, Mismatch};
use crate::{Counted, Reading, Search, Word};

/// One search from one start over the record.
#[derive(Clone, Debug)]
pub struct Row {
    pub search: Search,
    pub start: Start,
    /// Measurements a pass (its scans together), over passes and runs: the
    /// least, the median and the most.
    pub measurements: [u32; 3],
    /// Of every measurement, the thousandths the model answered.
    pub modelled: u32,
    /// The distance from the reference's result, the greater component's,
    /// over scans and runs: the median and the most.
    pub from_reference: [u16; 2],
    /// The distance from the fitted curve's least code, as above, over the
    /// scans whose two curves open upward.
    pub from_least: [u16; 2],
}

/// What the record gives besides the rows.
#[derive(Clone, Debug)]
pub struct Board {
    pub scans: usize,
    pub passes: usize,
    /// The reference's measurements a pass, as recorded: least, median,
    /// most.
    pub recorded: [u32; 3],
    /// One reading's noise; `None` where no code was read twice.
    pub noise: Option<Reading>,
    /// The reference's result against the fitted least, over the scans:
    /// median and most.
    pub reference_from_least: [u16; 2],
    pub rows: Vec<Row>,
}

/// Every search over `scans`, `runs` times each.
///
/// # Errors
///
/// [`Mismatch`]: the step scan replayed in a scan's order does not ask
/// its points: the reference is not the record's search.
pub fn compare(scans: &[Scan], dense: &[crate::dense::Row], runs: u32) -> Result<Board, Mismatch> {
    let mut references = Vec::new();
    for scan in scans {
        references.push(replay::check(scan)?);
    }
    // Each component's curve: the search's points and, where the record
    // holds a dense scan of the same pass and row, its points too.
    let curves: Vec<[Curve; 2]> = scans
        .iter()
        .map(|scan| {
            let row = dense
                .iter()
                .find(|row| (row.pass, row.row) == (scan.pass, scan.row));
            let curve = |component: crate::Component| {
                let mut points = scan.of(component).to_vec();
                if let Some(row) = row {
                    points.extend_from_slice(row.of(component));
                }
                Curve::of(&points)
            };
            [
                curve(crate::Component::First),
                curve(crate::Component::Second),
            ]
        })
        .collect();
    let leasts: Vec<Option<Word>> = curves
        .iter()
        .map(|[first, second]| Some([first.least()?, second.least()?]))
        .collect();
    let noise = replay::noise(scans);
    let mut recorded: BTreeMap<u32, u32> = BTreeMap::new();
    for scan in scans {
        let points = scan.points.iter().map(Vec::len).sum::<usize>();
        let entry = recorded.entry(scan.pass).or_default();
        *entry = entry.saturating_add(u32::try_from(points).unwrap_or(u32::MAX));
    }
    let mut reference_from_least: Vec<u16> = references
        .iter()
        .zip(&leasts)
        .filter_map(|(reference, least)| Some(distance(*reference, (*least)?)))
        .collect();
    let record = Record {
        scans,
        curves: &curves,
        references: &references,
        leasts: &leasts,
        noise: noise.unwrap_or(Reading::new(0)),
    };
    let mut rows = Vec::new();
    for start in [Start::Cold, Start::Warm { drift: 0 }] {
        for search in searches(start) {
            rows.push(record.row(search, start, runs));
        }
    }
    let mut recorded: Vec<u32> = recorded.into_values().collect();
    Ok(Board {
        scans: scans.len(),
        passes: recorded.len(),
        recorded: spread(&mut recorded),
        noise,
        reference_from_least: median_and_most(&mut reference_from_least),
        rows,
    })
}

/// The record's scans with what each search is measured against: their
/// curves, the reference's results, the fitted leasts, and the noise.
struct Record<'r> {
    scans: &'r [Scan],
    curves: &'r [[Curve; 2]],
    references: &'r [Word],
    leasts: &'r [Option<Word>],
    noise: Reading,
}

impl Record<'_> {
    /// `search` from `start` over every scan, `runs` times.
    fn row(&self, search: Search, start: Start, runs: u32) -> Row {
        let Self {
            scans,
            curves,
            references,
            leasts,
            noise,
        } = *self;
        let mut per_pass: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        let mut total = 0_u64;
        let mut modelled = 0_u64;
        let mut from_reference = Vec::new();
        let mut from_least = Vec::new();
        for (index, scan) in scans.iter().enumerate() {
            let from = match start {
                Start::Cold => scan.start(),
                Start::Warm { .. } => scans
                    .iter()
                    .zip(references)
                    .find(|(earlier, _)| {
                        earlier.row == scan.row && Some(earlier.pass) == scan.pass.checked_sub(1)
                    })
                    .map(|(_, reference)| *reference),
            };
            let (Some(from), Some(curves), Some(reference)) =
                (from, curves.get(index), references.get(index))
            else {
                continue;
            };
            for run in 0..runs {
                let seed = u64::from(run)
                    .wrapping_add(1)
                    .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                    ^ u64::try_from(index).unwrap_or_default();
                let mut lookup = Lookup::new(curves, noise, seed);
                let mut counted = Counted::new(&mut lookup);
                let found = search.run(&mut counted, from);
                let measurements = counted.measurements;
                let entry = per_pass.entry((scan.pass, run)).or_default();
                *entry = entry.saturating_add(measurements);
                total = total.saturating_add(u64::from(measurements));
                modelled = modelled.saturating_add(u64::from(lookup.modelled));
                from_reference.push(distance(found, *reference));
                if let Some(Some(least)) = leasts.get(index) {
                    from_least.push(distance(found, *least));
                }
            }
        }
        let mut passes: Vec<u32> = per_pass.into_values().collect();
        Row {
            search,
            start,
            measurements: spread(&mut passes),
            modelled: u32::try_from(
                modelled
                    .saturating_mul(1000)
                    .checked_div(total)
                    .unwrap_or_default(),
            )
            .unwrap_or(u32::MAX),
            from_reference: median_and_most(&mut from_reference),
            from_least: median_and_most(&mut from_least),
        }
    }
}

/// The greater component's distance between two words.
fn distance(a: Word, b: Word) -> u16 {
    let [a_first, a_second] = a;
    let [b_first, b_second] = b;
    a_first.abs_diff(b_first).max(a_second.abs_diff(b_second))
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

/// The board's table; with `conversion_nanos`, the cost of one conversion
/// with its pauses, each row's time a pass at two conversions a
/// measurement.
pub fn render(board: &Board, conversion_nanos: Option<u64>) -> String {
    let [low, median, high] = board.recorded;
    let [least_median, least_most] = board.reference_from_least;
    let noise = board.noise.map_or_else(
        || "none (no code read twice)".to_owned(),
        |noise| noise.get().to_string(),
    );
    let mut out = format!(
        "scans\t{}\npasses\t{}\nrecorded measurements a pass\t{low}/{median}/{high}\nnoise of one reading\t{noise}\nreference from the fitted least, median/max\t{least_median}/{least_most}\n\nsearch\tstart\tmeasurements a pass min/median/max\tconversions a pass, median\ttime a pass, median, us\tmodelled answers, per mille\tfrom reference median/max\tfrom fitted least median/max\n",
        board.scans, board.passes,
    );
    for row in &board.rows {
        let search = match row.search {
            Search::Step => "step".to_owned(),
            Search::Parabola { points } => format!("parabola {}", points.count()),
            Search::Golden { reach } => format!("golden {reach}"),
        };
        let start = match row.start {
            Start::Cold => "cold",
            Start::Warm { .. } => "warm",
        };
        let [low, median, high] = row.measurements;
        let conversions = u64::from(median).saturating_mul(2);
        let time = conversion_nanos.map_or_else(
            || "-".to_owned(),
            |nanos| (conversions.saturating_mul(nanos) / 1000).to_string(),
        );
        let [reference_median, reference_most] = row.from_reference;
        let [least_median, least_most] = row.from_least;
        out.push_str(&format!(
            "{search}\t{start}\t{low}/{median}/{high}\t{conversions}\t{time}\t{}\t{reference_median}/{reference_most}\t{least_median}/{least_most}\n",
            row.modelled,
        ));
    }
    out
}

#[cfg(test)]
mod tests;

/// One scan's candidate codes: the reference's result and each
/// parabola's, run once without added noise over the recorded curve.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Codes {
    pub pass: u32,
    pub row: u32,
    pub start: Word,
    pub reference: Word,
    pub parabola_three: Word,
    pub parabola_five: Word,
}

/// The candidate codes of every scan of `scans`, for the leakage left
/// after each to be measured.
///
/// # Errors
///
/// [`Mismatch`]: the step scan replayed in a scan's order does not ask
/// its points.
pub fn codes(scans: &[Scan]) -> Result<Vec<Codes>, Mismatch> {
    let mut found = Vec::new();
    for scan in scans {
        let reference = replay::check(scan)?;
        let Some(start) = scan.start() else {
            continue;
        };
        let curves = [
            Curve::of(scan.of(crate::Component::First)),
            Curve::of(scan.of(crate::Component::Second)),
        ];
        let run = |points| {
            let mut lookup = Lookup::new(&curves, Reading::new(0), 1);
            Search::Parabola { points }.run(&mut lookup, start)
        };
        found.push(Codes {
            pass: scan.pass,
            row: scan.row,
            start,
            reference,
            parabola_three: run(crate::parabola::Points::Three),
            parabola_five: run(crate::parabola::Points::Five),
        });
    }
    Ok(found)
}

/// The codes as a table, one scan a line: its pass, row, start, and each
/// candidate's two components.
pub fn render_codes(codes: &[Codes]) -> String {
    let mut out = String::from("pass\trow\tstart\treference\tparabola 3\tparabola 5\n");
    let word = |[first, second]: Word| format!("{first},{second}");
    for found in codes {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            found.pass,
            found.row,
            word(found.start),
            word(found.reference),
            word(found.parabola_three),
            word(found.parabola_five),
        ));
    }
    out
}
