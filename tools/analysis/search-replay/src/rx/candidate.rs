//! Candidates in the vendor's search's place, each replayed on a
//! search's record through its [`Model`]: a word the search recorded is
//! answered by its rounds there in the record's order, another (or one
//! asked more often than recorded) by the model, and the answers the
//! model gave are counted. Each candidate runs on a model of its own.
//!
//! - [`Candidate::Vendor`]: the vendor's step, the reference.
//! - [`Candidate::Line`]: after the first step, each component's next code
//!   is the zero of the line through its last two observations (where the
//!   code moved and the offset changed), else the vendor's step.
//! - [`Candidate::Average`]: each estimate the mean of a fixed number of
//!   attempts, in place of the least power's one; the attempts the record
//!   does not hold are modelled as its mean.
//! - [`Candidate::Check`]: one estimate at the word the search starts
//!   from, no round where it is under the threshold: what the vendor's
//!   search already does, counted.

use super::line::{Answer, Model, Point};
use super::rule::{Rule, Step};
use super::{Attempt, Observed, Search, Stage, estimates};

/// A candidate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Candidate {
    Vendor,
    Line,
    Average { attempts: usize },
    Check,
}

impl Candidate {
    pub fn name(self) -> String {
        match self {
            Self::Vendor => "vendor's step".to_owned(),
            Self::Line => "line solved".to_owned(),
            Self::Average { attempts } => format!("average of {attempts}"),
            Self::Check => "check first".to_owned(),
        }
    }
}

/// What a candidate did on one search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Outcome {
    pub rounds: usize,
    pub attempts: usize,
    /// The rounds the model answered.
    pub modelled: usize,
    /// The attempts the record held, and those modelled.
    pub attempts_modelled: usize,
    /// The word it left, and the offset its last round observed there.
    pub end: [u16; 2],
    pub offset: [i32; 2],
    /// Whether its last round converged.
    pub converged: bool,
    /// Whether the check alone ended it: its first round converged.
    pub first: bool,
}

/// A candidate's tally while it runs.
#[derive(Default)]
struct Tally {
    rounds: usize,
    attempts: usize,
    modelled: usize,
    attempts_modelled: usize,
}

impl Tally {
    fn count(&mut self, answer: Answer, attempts: usize, modelled_attempts: usize) {
        self.rounds = self.rounds.saturating_add(1);
        self.attempts = self.attempts.saturating_add(attempts);
        self.attempts_modelled = self.attempts_modelled.saturating_add(modelled_attempts);
        if matches!(answer, Answer::Modelled(_) | Answer::Repeated(_)) {
            self.modelled = self.modelled.saturating_add(1);
        }
    }
}

/// `candidate` on `search` under `rule`, its answers from `model`: none
/// where the model answers no word.
pub fn run(
    candidate: Candidate,
    search: &Search,
    rule: Rule,
    model: &mut Model,
) -> Option<Outcome> {
    let start = model.recorded().first()?.codes;
    let mut tally = Tally::default();
    let mut codes = start;
    let mut history: Vec<Point> = Vec::new();
    let mut last: Option<Point> = None;
    let mut converged = false;
    let mut first = false;
    for round in 0..rule.rounds() {
        let answer = model.answer(codes)?;
        let (point, attempts, modelled_attempts) = match candidate {
            Candidate::Average { attempts } => averaged(search, answer, attempts),
            Candidate::Vendor | Candidate::Line | Candidate::Check => {
                let point = answer.point();
                let modelled = if matches!(answer, Answer::Modelled(_) | Answer::Repeated(_)) {
                    point.attempts
                } else {
                    0
                };
                (point, point.attempts, modelled)
            }
        };
        tally.count(answer, attempts, modelled_attempts);
        last = Some(point);
        let step = rule.step(codes, point.observed);
        history.push(point);
        match step {
            Step::Converged => {
                converged = true;
                first = round == 0;
                break;
            }
            Step::Next(next) => {
                codes = match candidate {
                    Candidate::Line => solved(&history, next, rule),
                    Candidate::Vendor | Candidate::Average { .. } | Candidate::Check => next,
                };
            }
        }
    }
    let last = last?;
    Some(Outcome {
        rounds: tally.rounds,
        attempts: tally.attempts,
        modelled: tally.modelled,
        attempts_modelled: tally.attempts_modelled,
        end: last.codes,
        offset: last.observed.offset,
        converged,
        first,
    })
}

/// The next word of the line: each component whose last two observations
/// moved the code and changed the offset goes to the zero of the line
/// through them; another takes the vendor's `step`.
fn solved(history: &[Point], step: [u16; 2], rule: Rule) -> [u16; 2] {
    let [.., before, last] = history else {
        return step;
    };
    let threshold = rule.threshold();
    let mut next = step;
    for (component, code) in next.iter_mut().enumerate() {
        let (Some(&c0), Some(&c1)) = (before.codes.get(component), last.codes.get(component))
        else {
            continue;
        };
        let (Some(&d0), Some(&d1)) = (
            before.observed.offset.get(component),
            last.observed.offset.get(component),
        ) else {
            continue;
        };
        if d1.saturating_abs() <= threshold {
            // Under the threshold: the code stays, as the vendor's.
            continue;
        }
        let moved = i64::from(c1).saturating_sub(i64::from(c0));
        let changed = i64::from(d1).saturating_sub(i64::from(d0));
        let Some(shift) = i64::from(d1)
            .saturating_mul(moved)
            .checked_div(changed)
            .filter(|_| moved != 0)
        else {
            continue;
        };
        let zero = i64::from(c1).saturating_sub(shift).clamp(0, 511);
        *code = u16::try_from(zero).unwrap_or(*code);
    }
    next
}

/// The answer at a word with each estimate the mean of `attempts`
/// attempts: a recorded round's attempts first, the rest modelled as
/// their mean; a modelled round's all modelled. The point, the attempts
/// made, and those modelled.
fn averaged(search: &Search, answer: Answer, attempts: usize) -> (Point, usize, usize) {
    let estimates_a_round = match search.stage {
        Stage::Radio => 1,
        Stage::Baseband => 2,
    };
    let made = attempts.saturating_mul(estimates_a_round);
    let Answer::Recorded(point) = answer else {
        return (answer.point(), made, made);
    };
    let Some(round) = search.rounds.get(point.round) else {
        return (point, made, made);
    };
    let Some(split) = estimates(search.stage, &round.attempts) else {
        return (point, made, made);
    };
    let mut rest = round.attempts.as_slice();
    let mut means: Vec<Attempt> = Vec::new();
    let mut held: usize = 0;
    for estimate in split {
        let (these, after) = rest.split_at(estimate.attempts.min(rest.len()));
        rest = after;
        let taken = these.get(..attempts.min(these.len())).unwrap_or_default();
        held = held.saturating_add(taken.len());
        means.push(mean(taken));
    }
    let observed = match (search.stage, means.as_slice()) {
        (Stage::Radio, [one]) => Observed {
            offset: [one.i, one.q],
            power: one.power,
        },
        (Stage::Baseband, [low, high]) => Observed {
            offset: [high.i.saturating_sub(low.i), high.q.saturating_sub(low.q)],
            power: high.power.max(low.power),
        },
        _ => point.observed,
    };
    (
        Point {
            observed,
            attempts: made,
            ..point
        },
        made,
        made.saturating_sub(held),
    )
}

/// The mean of `attempts`, each part rounded toward zero.
fn mean(attempts: &[Attempt]) -> Attempt {
    let count = i32::try_from(attempts.len()).unwrap_or(i32::MAX).max(1);
    let [i, q, power] = attempts.iter().fold([0_i32; 3], |[i, q, power], attempt| {
        [
            i.saturating_add(attempt.i),
            q.saturating_add(attempt.q),
            power.saturating_add(attempt.power),
        ]
    });
    let part = |sum: i32| sum.checked_div(count).unwrap_or(0);
    Attempt {
        i: part(i),
        q: part(q),
        power: part(power),
    }
}

#[cfg(test)]
mod tests;
