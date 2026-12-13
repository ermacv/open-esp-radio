//! The surroundings read before the heavy branch (oer-notes `tasks/673`):
//! where in a pass the receive search loses its attempts, what a few
//! estimates made first would have said of the pass, what an early end
//! would save and give up, and the pass's transmit and receive parts apart.
//!
//! A pass's estimates are read in their order, each by the estimate's rule
//! ([`super::estimates`]); a round no split explains is counted and left
//! out. A pass is busy where any of its estimates was exhausted. A reading
//! is the pass's own estimates, read as if made only to judge the channel:
//! the record holds no estimate made for that, so a reading's verdict is
//! what those estimates said and its cost their attempts.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{Bank, Ended, Estimate, Refusal, Search, Stage, estimates};

/// The readings' lengths in estimates.
pub const READINGS: [usize; 4] = [1, 2, 4, 8];
/// The early ends: the n-th exhausted estimate.
pub const ENDS: [usize; 3] = [1, 2, 4];

/// One record read: its label, its searches, and each pass's transmit
/// points.
pub struct Record<'r> {
    pub label: &'r str,
    pub searches: &'r [Search],
    pub transmit: &'r [Transmit],
}

/// One pass's transmit part: whether the pass lost points, and its points
/// by kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Transmit {
    pub pass: u32,
    pub dropped: u32,
    pub kinds: BTreeMap<String, usize>,
}

#[derive(Deserialize)]
struct Pass {
    pass: u32,
    dropped: u32,
    points: Vec<Point>,
}

#[derive(Deserialize)]
struct Point {
    kind: String,
}

/// Each pass's transmit points of the record `json`, by kind (`tx_…`).
///
/// # Errors
///
/// [`Refusal::Json`]: the JSON is not a record.
pub fn transmit(json: &[u8]) -> Result<Vec<Transmit>, Refusal> {
    let passes: Vec<Pass> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    Ok(passes
        .into_iter()
        .map(|pass| {
            let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
            for point in pass
                .points
                .iter()
                .filter(|point| point.kind.starts_with("tx_"))
            {
                let count = kinds.entry(point.kind.clone()).or_default();
                *count = count.saturating_add(1);
            }
            Transmit {
                pass: pass.pass,
                dropped: pass.dropped,
                kinds,
            }
        })
        .collect())
}

/// A gain: its stage, its bank and its index.
type Gain = (Stage, Bank, u8);

/// One estimate of a pass, with its search's place in the pass and gain.
#[derive(Clone, Copy, Debug)]
struct Placed {
    search: usize,
    gain: Gain,
    estimate: Estimate,
}

/// One pass's receive part, in its order.
struct ReceivePass {
    pass: u32,
    estimates: Vec<Placed>,
    /// Each search's convergence, in the pass's order.
    converged: Vec<bool>,
    /// Rounds no split of the estimate's rule explains.
    unexplained: usize,
}

impl ReceivePass {
    fn attempts(estimates: &[Placed]) -> usize {
        estimates.iter().fold(0, |sum, placed| {
            sum.saturating_add(placed.estimate.attempts)
        })
    }

    fn exhausted(placed: &Placed) -> bool {
        placed.estimate.ended == Ended::Exhausted
    }

    fn busy(&self) -> bool {
        self.estimates.iter().any(Self::exhausted)
    }
}

fn passes(searches: &[Search]) -> Vec<ReceivePass> {
    let mut passes: Vec<ReceivePass> = Vec::new();
    for search in searches {
        if passes.last().is_none_or(|last| last.pass != search.pass) {
            passes.push(ReceivePass {
                pass: search.pass,
                estimates: Vec::new(),
                converged: Vec::new(),
                unexplained: 0,
            });
        }
        let Some(pass) = passes.last_mut() else {
            continue;
        };
        let place = pass.converged.len();
        pass.converged.push(search.converged);
        for round in &search.rounds {
            match estimates(search.stage, &round.attempts) {
                Some(found) => pass
                    .estimates
                    .extend(found.into_iter().map(|estimate| Placed {
                        search: place,
                        gain: (search.stage, search.bank, search.index),
                        estimate,
                    })),
                None => pass.unexplained = pass.unexplained.saturating_add(1),
            }
        }
    }
    passes
}

const fn gain_name((stage, bank, index): Gain) -> (&'static str, &'static str, u8) {
    (
        match stage {
            Stage::Radio => "radio",
            Stage::Baseband => "baseband",
        },
        match bank {
            Bank::Shared => "shared",
            Bank::Wifi => "Wi-Fi",
        },
        index,
    )
}

fn percent(part: usize, whole: usize) -> String {
    part.saturating_mul(100)
        .checked_div(whole)
        .map_or_else(|| "-".to_owned(), |share| format!("{share} %"))
}

/// The lengths of the runs of exhausted estimates in `estimates`.
fn runs(estimates: &[Placed]) -> Vec<usize> {
    let mut runs = Vec::new();
    let mut current = 0_usize;
    for placed in estimates {
        if ReceivePass::exhausted(placed) {
            current = current.saturating_add(1);
        } else {
            if current != 0 {
                runs.push(current);
            }
            current = 0;
        }
    }
    if current != 0 {
        runs.push(current);
    }
    runs
}

/// The runs of `exhausted` among `estimates` expected were they in a random
/// order, in tenths: m (n − m + 1) / n.
fn expected_runs_tenths(estimates: usize, exhausted: usize) -> usize {
    exhausted
        .saturating_mul(estimates.saturating_sub(exhausted).saturating_add(1))
        .saturating_mul(10)
        .checked_div(estimates)
        .unwrap_or(0)
}

/// The first gain, in the passes' order, whose estimates were exhausted in
/// any pass: where a reading would see the channel.
fn first_lossy_gain(passes: &[ReceivePass]) -> Option<Gain> {
    passes
        .iter()
        .flat_map(|pass| pass.estimates.iter())
        .find(|placed| ReceivePass::exhausted(placed))
        .map(|placed| placed.gain)
}

/// The four outcomes of a reading and its cost.
#[derive(Default)]
struct Outcomes {
    clear_clear: usize,
    busy_busy: usize,
    clear_busy: usize,
    busy_clear: usize,
    attempts: usize,
    /// The receive attempts of the passes the reading called busy.
    deferred: usize,
}

/// A reading of `k` estimates of each pass, from the first at `at` (the
/// pass's first where none).
fn read(passes: &[ReceivePass], k: usize, at: Option<Gain>) -> Outcomes {
    let mut outcomes = Outcomes::default();
    for pass in passes {
        let start = at.map_or(Some(0), |gain| {
            pass.estimates.iter().position(|placed| placed.gain == gain)
        });
        let Some(start) = start else {
            continue;
        };
        let reading = pass
            .estimates
            .get(start..start.saturating_add(k).min(pass.estimates.len()))
            .unwrap_or(&[]);
        let said_busy = reading.iter().any(ReceivePass::exhausted);
        outcomes.attempts = outcomes
            .attempts
            .saturating_add(ReceivePass::attempts(reading));
        let slot = match (said_busy, pass.busy()) {
            (false, false) => &mut outcomes.clear_clear,
            (true, true) => &mut outcomes.busy_busy,
            (false, true) => &mut outcomes.clear_busy,
            (true, false) => &mut outcomes.busy_clear,
        };
        *slot = slot.saturating_add(1);
        if said_busy {
            outcomes.deferred = outcomes
                .deferred
                .saturating_add(ReceivePass::attempts(&pass.estimates));
        }
    }
    outcomes
}

/// What ending the receive part at its `n`-th exhausted estimate saves and
/// gives up, over `passes`: passes stopped, attempts saved, searches not
/// finished and of those the ones that converged in the record.
fn early_end(passes: &[ReceivePass], n: usize) -> (usize, usize, usize, usize) {
    let (mut stopped, mut saved, mut unfinished, mut converged) =
        (0_usize, 0_usize, 0_usize, 0_usize);
    for pass in passes {
        let Some(stop) = pass
            .estimates
            .iter()
            .enumerate()
            .filter(|(_, placed)| ReceivePass::exhausted(placed))
            .nth(n.saturating_sub(1))
            .map(|(at, _)| at)
        else {
            continue;
        };
        stopped = stopped.saturating_add(1);
        saved = saved.saturating_add(ReceivePass::attempts(
            pass.estimates.get(stop.saturating_add(1)..).unwrap_or(&[]),
        ));
        let from = pass.estimates.get(stop).map_or(0, |placed| placed.search);
        let left = pass.converged.get(from..).unwrap_or(&[]);
        unfinished = unfinished.saturating_add(left.len());
        converged = converged.saturating_add(left.iter().filter(|done| **done).count());
    }
    (stopped, saved, unfinished, converged)
}

/// The tables of `records`.
pub fn report(records: &[Record<'_>]) -> String {
    let read_passes: Vec<(&str, Vec<ReceivePass>, &[Transmit])> = records
        .iter()
        .map(|record| (record.label, passes(record.searches), record.transmit))
        .collect();
    let mut out = String::from(
        "1. Where the lost attempts lie: each pass's estimates in their order\n\n\
         | record | pass | estimates | attempts | quiet | after three | exhausted | their attempts | runs of exhausted | runs expected in a random order | unexplained rounds |\n\
         |---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for (label, passes, _) in &read_passes {
        for pass in passes {
            let count = |ended: Ended| {
                pass.estimates
                    .iter()
                    .filter(|placed| placed.estimate.ended == ended)
                    .count()
            };
            let exhausted = count(Ended::Exhausted);
            let lost: Vec<Placed> = pass
                .estimates
                .iter()
                .copied()
                .filter(ReceivePass::exhausted)
                .collect();
            let attempts = ReceivePass::attempts(&pass.estimates);
            let runs = runs(&pass.estimates);
            let tenths = expected_runs_tenths(pass.estimates.len(), exhausted);
            out.push_str(&format!(
                "| {label} | {} | {} | {attempts} | {} | {} | {exhausted} | {} ({}) | {} | {}.{} | {} |\n",
                pass.pass,
                pass.estimates.len(),
                count(Ended::Quiet),
                count(Ended::Settled),
                ReceivePass::attempts(&lost),
                percent(ReceivePass::attempts(&lost), attempts),
                if runs.is_empty() {
                    "none".to_owned()
                } else {
                    runs.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ")
                },
                tenths / 10,
                tenths % 10,
                pass.unexplained,
            ));
        }
    }
    out.push_str(
        "\nBy gain, every pass: the gains whose estimates were exhausted\n\n\
         | record | gain | searches | estimates | exhausted | attempts | of them in exhausted estimates |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for (label, passes, _) in &read_passes {
        let mut gains: Vec<Gain> = Vec::new();
        let mut table: BTreeMap<Gain, (usize, usize, usize, usize)> = BTreeMap::new();
        for pass in passes {
            let mut searches_seen: Vec<usize> = Vec::new();
            for placed in &pass.estimates {
                if !gains.contains(&placed.gain) {
                    gains.push(placed.gain);
                }
                let row = table.entry(placed.gain).or_default();
                if !searches_seen.contains(&placed.search) {
                    searches_seen.push(placed.search);
                    row.0 = row.0.saturating_add(1);
                }
                row.1 = row.1.saturating_add(1);
                row.3 = row.3.saturating_add(placed.estimate.attempts);
                if ReceivePass::exhausted(placed) {
                    row.2 = row.2.saturating_add(1);
                }
            }
        }
        for gain in gains {
            let Some(&(searches, estimates, exhausted, attempts)) = table.get(&gain) else {
                continue;
            };
            if exhausted == 0 {
                continue;
            }
            let lost: usize = passes
                .iter()
                .flat_map(|pass| pass.estimates.iter())
                .filter(|placed| placed.gain == gain && ReceivePass::exhausted(placed))
                .fold(0, |sum, placed| {
                    sum.saturating_add(placed.estimate.attempts)
                });
            let (stage, bank, index) = gain_name(gain);
            out.push_str(&format!(
                "| {label} | {stage} {bank} {index} | {searches} | {estimates} | {exhausted} | {attempts} | {lost} ({}) |\n",
                percent(lost, attempts)
            ));
        }
    }
    out.push_str(
        "\n2. A reading before the branch: k estimates of each pass, made first only to judge the channel (busy: any exhausted); the pass was busy where any of its estimates was\n\n\
         | record | read at | k | said clear, was clear | said busy, was busy | said clear, was busy | said busy, was clear | the reading's attempts | the receive attempts of the passes it called busy |\n\
         |---|---|---|---|---|---|---|---|---|\n",
    );
    for (label, passes, _) in &read_passes {
        let lossy = first_lossy_gain(passes);
        let mut places = vec![("the pass's start".to_owned(), None)];
        if let Some(gain) = lossy {
            let (stage, bank, index) = gain_name(gain);
            places.push((format!("{stage} {bank} {index}"), Some(gain)));
        }
        for (name, at) in &places {
            for k in READINGS {
                let outcomes = read(passes, k, *at);
                out.push_str(&format!(
                    "| {label} | {name} | {k} | {} | {} | {} | {} | {} | {} |\n",
                    outcomes.clear_clear,
                    outcomes.busy_busy,
                    outcomes.clear_busy,
                    outcomes.busy_clear,
                    outcomes.attempts,
                    outcomes.deferred,
                ));
            }
        }
    }
    out.push_str(
        "\n3. An early end: the receive part stopped at its n-th exhausted estimate, the codes left as they were\n\n\
         | record | n | passes stopped | attempts saved | of all receive attempts | searches not finished | of them converged in the record |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for (label, passes, _) in &read_passes {
        let all: usize = passes.iter().fold(0, |sum, pass| {
            sum.saturating_add(ReceivePass::attempts(&pass.estimates))
        });
        for n in ENDS {
            let (stopped, saved, unfinished, converged) = early_end(passes, n);
            out.push_str(&format!(
                "| {label} | {n} | {stopped} | {saved} | {} | {unfinished} | {converged} |\n",
                percent(saved, all)
            ));
        }
    }
    out.push_str(
        "\n4. The parts apart: passes that lost no points (a pass that did lost its last points, the transmit part's in these records)\n\n\
         | record | passes | transmit points a pass, by kind | receive estimates a pass | receive attempts a pass |\n\
         |---|---|---|---|---|\n",
    );
    for (label, passes, transmit) in &read_passes {
        let whole: Vec<&Transmit> = transmit.iter().filter(|pass| pass.dropped == 0).collect();
        let count = whole.len();
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for pass in &whole {
            for (kind, points) in &pass.kinds {
                let total = kinds.entry(kind.as_str()).or_default();
                *total = total.saturating_add(*points);
            }
        }
        let receive: Vec<&ReceivePass> = passes
            .iter()
            .filter(|pass| whole.iter().any(|whole| whole.pass == pass.pass))
            .collect();
        let estimates = receive.iter().fold(0_usize, |sum, pass| {
            sum.saturating_add(pass.estimates.len())
        });
        let attempts = receive.iter().fold(0_usize, |sum, pass| {
            sum.saturating_add(ReceivePass::attempts(&pass.estimates))
        });
        let mean = |total: usize| total.checked_div(count).unwrap_or(0);
        out.push_str(&format!(
            "| {label} | {count} | {} | {} | {} |\n",
            kinds
                .iter()
                .map(|(kind, total)| format!("{kind} {}", mean(*total)))
                .collect::<Vec<_>>()
                .join(", "),
            mean(estimates),
            mean(attempts),
        ));
    }
    out
}

#[cfg(test)]
mod tests;
