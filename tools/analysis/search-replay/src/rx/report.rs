//! The tables of one record: what its searches are made of, each radio
//! gain's population, each gain's line, and each candidate replayed.
//! Means and shares are in tenths.

use std::collections::{BTreeMap, BTreeSet};

use super::candidate::{self, Candidate, Outcome};
use super::line::{self, Measured, Model};
use super::rule::{self, Population};
use super::{Bank, Ended, Search, Stage, estimates};

/// The candidates, in the order the table prints them.
pub const CANDIDATES: [Candidate; 4] = [
    Candidate::Vendor,
    Candidate::Line,
    Candidate::Average { attempts: 3 },
    Candidate::Check,
];

/// `value` tenths as a decimal.
fn tenths(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let value = value.unsigned_abs();
    format!(
        "{sign}{}.{}",
        value.checked_div(10).unwrap_or(0),
        value.checked_rem(10).unwrap_or(0)
    )
}

/// `part` of `whole` in tenths: a mean, or with 1000 a share in tenths of
/// a percent.
fn ratio(part: usize, whole: usize, scale: u64) -> i64 {
    let (Ok(part), Ok(whole)) = (u64::try_from(part), u64::try_from(whole)) else {
        return 0;
    };
    part.saturating_mul(scale)
        .checked_div(whole)
        .and_then(|value| i64::try_from(value).ok())
        .unwrap_or(0)
}

const fn bank_name(bank: Bank) -> &'static str {
    match bank {
        Bank::Shared => "shared",
        Bank::Wifi => "Wi-Fi",
    }
}

const fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Radio => "radio",
        Stage::Baseband => "baseband",
    }
}

/// The table of what `searches` are made of, each stage apart.
pub fn composition(searches: &[Search]) -> String {
    let passes = searches
        .iter()
        .map(|search| search.pass)
        .collect::<BTreeSet<_>>()
        .len();
    let mut out = format!(
        "{passes} passes\n| stage | searches | rounds a search (mean, most) | first round ends it | attempts an estimate (mean, most) | ended quiet / after three / exhausted | attempts a pass | rounds no split explains |\n|---|---|---|---|---|---|---|---|\n"
    );
    for stage in [Stage::Radio, Stage::Baseband] {
        if !searches.iter().any(|search| search.stage == stage) {
            continue;
        }
        let these: Vec<&Search> = searches
            .iter()
            .filter(|search| search.stage == stage)
            .collect();
        let rounds: usize = these.iter().map(|search| search.rounds.len()).sum();
        let most = these
            .iter()
            .map(|search| search.rounds.len())
            .max()
            .unwrap_or(0);
        let first = these
            .iter()
            .filter(|search| search.rounds.len() == 1)
            .count();
        let mut ended: BTreeMap<Ended, usize> = BTreeMap::new();
        let (mut made, mut estimates_made, mut most_attempts, mut unexplained) =
            (0_usize, 0_usize, 0_usize, 0_usize);
        let mut attempts: usize = 0;
        for search in &these {
            for round in &search.rounds {
                attempts = attempts.saturating_add(round.attempts.len());
                let Some(split) = estimates(stage, &round.attempts) else {
                    unexplained = unexplained.saturating_add(1);
                    continue;
                };
                for estimate in split {
                    let count = ended.entry(estimate.ended).or_default();
                    *count = count.saturating_add(1);
                    made = made.saturating_add(estimate.attempts);
                    estimates_made = estimates_made.saturating_add(1_usize);
                    most_attempts = most_attempts.max(estimate.attempts);
                }
            }
        }
        let count = |how| ended.get(&how).copied().unwrap_or(0);
        out.push_str(&format!(
            "| {} | {} | {}, {most} | {} % | {}, {most_attempts} | {} / {} / {} | {} | {unexplained} |\n",
            stage_name(stage),
            these.len(),
            tenths(ratio(rounds, these.len(), 10)),
            tenths(ratio(first, these.len(), 1000)),
            tenths(ratio(made, estimates_made, 10)),
            count(Ended::Quiet),
            count(Ended::Settled),
            count(Ended::Exhausted),
            tenths(ratio(attempts, passes, 10)),
        ));
    }
    out
}

/// The radio gains' populations.
pub fn populations(populations: &BTreeMap<u8, Population>) -> String {
    let mut out = String::from(
        "| radio gain | population (least that replays every search) | populations that do |\n|---|---|---|\n",
    );
    for (index, population) in populations {
        out.push_str(&match population {
            Population::Least {
                population,
                consistent,
            } => format!("| {index} | {population} | {consistent} |\n"),
            Population::None => format!("| {index} | none | 0 |\n"),
        });
    }
    out
}

/// Each gain's line.
pub fn lines(lines: &BTreeMap<line::Gain, Measured>) -> String {
    let mut out = String::from(
        "| gain | slope I (q1, median, q3; n) | slope Q (q1, median, q3; n) | residual (median, most) | estimate noise (rms of a repeat / sqrt 2; n) | attempt noise (rms; n) |\n|---|---|---|---|---|---|\n",
    );
    let slope = |slopes: &[i64]| {
        let mut sorted = slopes.to_vec();
        line::quartiles(&mut sorted).map_or_else(
            || format!("- ; {}", slopes.len()),
            |[low, middle, high]| {
                let hundredths = |value: i64| tenths(value.checked_div(10).unwrap_or(0));
                format!(
                    "{}, {}, {}; {}",
                    hundredths(low),
                    hundredths(middle),
                    hundredths(high),
                    slopes.len()
                )
            },
        )
    };
    for ((stage, bank, index), measured) in lines {
        let [i, q] = &measured.slopes;
        let mut residuals = measured.residuals.clone();
        let residual = line::median(&mut residuals).map_or_else(
            || "-".to_owned(),
            |median| {
                format!(
                    "{}, {}",
                    tenths(median),
                    tenths(residuals.iter().copied().max().unwrap_or(0))
                )
            },
        );
        // A repeat's difference holds two estimates' noise: its rms over
        // the root of two, in tenths.
        let repeats: Vec<i64> = measured
            .repeats
            .iter()
            .map(|value| value.saturating_mul(10))
            .collect();
        let estimate = line::rms(&repeats).map_or_else(
            || "-".to_owned(),
            |rms| tenths(rms.saturating_mul(1000).checked_div(1414).unwrap_or(0)),
        );
        let attempt = line::rms(&measured.attempts).map_or_else(|| "-".to_owned(), tenths);
        out.push_str(&format!(
            "| {} {} {index} | {} | {} | {residual} | {estimate}; {} | {attempt}; {} |\n",
            stage_name(*stage),
            bank_name(*bank),
            slope(i),
            slope(q),
            measured.repeats.len(),
            measured.attempts.len(),
        ));
    }
    out
}

/// Each candidate on `searches`, each stage apart, against the vendor's
/// replay.
pub fn candidates(
    searches: &[Search],
    populations: &BTreeMap<u8, Population>,
    lines: &BTreeMap<line::Gain, Measured>,
) -> String {
    let passes = searches
        .iter()
        .map(|search| search.pass)
        .collect::<BTreeSet<_>>()
        .len();
    let mut out = String::from(
        "| stage | candidate | searches | rounds a pass | attempts a pass | rounds modelled | attempts modelled | word as the vendor's | code from the vendor's (mean, most) | converged | offset left (mean) |\n|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    let mut replayed = 0_usize;
    let mut matched = 0_usize;
    for stage in [Stage::Radio, Stage::Baseband] {
        if !searches.iter().any(|search| search.stage == stage) {
            continue;
        }
        let mut outcomes: Vec<(Outcome, [Option<Outcome>; 4])> = Vec::new();
        for search in searches.iter().filter(|search| search.stage == stage) {
            let Some(rule) = rule::rule_of(search, populations) else {
                continue;
            };
            let slope = line::slopes(lines, line::gain(search));
            let run = |candidate| {
                candidate::run(candidate, search, rule, &mut Model::new(search, slope)?)
            };
            let Some(vendor) = run(Candidate::Vendor) else {
                continue;
            };
            replayed = replayed.saturating_add(1);
            if vendor.end == search.end && vendor.modelled == 0 {
                matched = matched.saturating_add(1);
            }
            outcomes.push((vendor, CANDIDATES.map(run)));
        }
        for (at, candidate) in CANDIDATES.iter().enumerate() {
            let ran: Vec<(Outcome, Outcome)> = outcomes
                .iter()
                .filter_map(|(vendor, each)| Some((*vendor, (*each.get(at)?)?)))
                .collect();
            let total = |part: fn(&Outcome) -> usize| {
                ran.iter().map(|(_, outcome)| part(outcome)).sum::<usize>()
            };
            let rounds = total(|outcome| outcome.rounds);
            let attempts = total(|outcome| outcome.attempts);
            let same = ran
                .iter()
                .filter(|(vendor, outcome)| vendor.end == outcome.end)
                .count();
            let apart: Vec<usize> = ran
                .iter()
                .map(|(vendor, outcome)| {
                    vendor
                        .end
                        .iter()
                        .zip(outcome.end)
                        .map(|(&was, is)| usize::from(was.abs_diff(is)))
                        .max()
                        .unwrap_or(0)
                })
                .collect();
            let offset: usize = ran
                .iter()
                .map(|(_, outcome)| {
                    outcome
                        .offset
                        .iter()
                        .map(|offset| usize::try_from(offset.unsigned_abs()).unwrap_or(usize::MAX))
                        .max()
                        .unwrap_or(0)
                })
                .fold(0, usize::saturating_add);
            let converged = ran.iter().filter(|(_, outcome)| outcome.converged).count();
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} % | {} % | {} % | {}, {} | {} % | {} |\n",
                stage_name(stage),
                candidate.name(),
                ran.len(),
                tenths(ratio(rounds, passes, 10)),
                tenths(ratio(attempts, passes, 10)),
                tenths(ratio(total(|outcome| outcome.modelled), rounds, 1000)),
                tenths(ratio(
                    total(|outcome| outcome.attempts_modelled),
                    attempts,
                    1000
                )),
                tenths(ratio(same, ran.len(), 1000)),
                tenths(ratio(apart.iter().sum(), ran.len(), 10)),
                apart.iter().max().copied().unwrap_or(0),
                tenths(ratio(converged, ran.len(), 1000)),
                tenths(ratio(offset, ran.len(), 10)),
            ));
        }
        let first = outcomes.iter().filter(|(vendor, _)| vendor.first).count();
        out.push_str(&format!(
            "| {} | (check: the first round ends it) | {first} of {} | | | | | | | | |\n",
            stage_name(stage),
            outcomes.len()
        ));
    }
    out.push_str(&format!(
            "\nThe vendor's replay leaves the recorded word with no modelled round in {matched} of {replayed} searches.\n"
    ));
    out
}

/// The whole report of one record, `label`.
pub fn report(label: &str, searches: &[Search]) -> String {
    let populations = rule::populations(searches);
    let lines = line::measured(searches);
    format!(
        "## {label}\n\n{}\n{}\n{}\n{}",
        composition(searches),
        self::populations(&populations),
        self::lines(&lines),
        candidates(searches, &populations, &lines)
    )
}

#[cfg(test)]
mod tests;
