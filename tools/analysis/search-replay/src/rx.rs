//! The receive DC search, replayed from a board's record: what a search is
//! made of, the line of the offset against the code, and candidates in its
//! place.
//!
//! A search moves a code word of two components (I and Q) so that the
//! offset the receiver measures on each falls under a threshold. Each round
//! forces the word and estimates; an estimate is the least power of up to
//! eight attempts, ended early when the least is quiet enough. A radio
//! stage's round makes one estimate; a baseband round makes two, at a low
//! and a high level, and observes their difference.
//!
//! The record names each search (`rx_search`), each round's word
//! (`rx_codes`), each attempt (`rx_attempt`: I, Q and the power) and the
//! search's end (`rx_end`). It does not say which attempts an estimate
//! admitted: [`estimates`] splits a round's attempts by the estimate's rule
//! on the powers alone, and a round no split explains is counted.

use serde::Deserialize;

pub mod candidate;
pub mod line;
pub mod report;
pub mod rule;
pub mod surroundings;
pub mod timed;
pub mod unconverged;

/// A search's stage.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Stage {
    /// The radio stage: one estimate a round, its offset observed.
    Radio,
    /// The baseband: two estimates a round, their difference observed.
    Baseband,
}

/// The gain table a search belongs to.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Bank {
    Shared,
    Wifi,
}

/// One attempt of an estimate: the offset on I and Q and the power.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attempt {
    pub i: i32,
    pub q: i32,
    pub power: i32,
}

/// One round: the word forced and the attempts made at it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Round {
    pub codes: [u16; 2],
    pub attempts: Vec<Attempt>,
}

/// One search of the record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Search {
    pub pass: u32,
    pub bank: Bank,
    /// The gain's index in its table.
    pub index: u8,
    pub stage: Stage,
    pub rounds: Vec<Round>,
    /// The word the search left, and whether it converged.
    pub end: [u16; 2],
    pub converged: bool,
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
    RxSearch {
        bank: String,
        index: u8,
        radio: bool,
    },
    RxCodes {
        i: u16,
        q: u16,
    },
    RxAttempt {
        i: i32,
        q: i32,
        power: i32,
    },
    RxEnd {
        converged: bool,
        i: u16,
        q: u16,
    },
    #[serde(other)]
    Other,
}

/// Why a record is not read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// Not the record's JSON.
    Json(String),
    /// A pass lost points.
    Dropped { pass: u32, dropped: u32 },
    /// A bank other than the two.
    Bank { pass: u32, bank: String },
    /// A word, an attempt or an end outside a search, or an attempt before
    /// its round's word.
    Outside { pass: u32 },
    /// A search that has no round, or no end before the next.
    Unended { pass: u32 },
}

/// A search being read: its head and its rounds so far.
struct Open {
    bank: Bank,
    index: u8,
    stage: Stage,
    rounds: Vec<Round>,
}

/// What a reading does with a pass that lost points.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Drops {
    /// It refuses the record.
    Refuse,
    /// It keeps the pass's searches that end, and counts a search the
    /// pass's end cuts off. A probe's journal loses the points past its
    /// capacity, at the pass's end (oer-notes
    /// `research/657-loud-series-2026-12-12.md`: the drops are counted
    /// where the journal is full), so a search that ends lost nothing.
    KeepEnded,
}

/// The searches of the record `json`, in its order.
///
/// # Errors
///
/// [`Refusal`]: the JSON is not a record, a pass lost points, names
/// another bank, holds a point outside a search, or a search does not end.
pub fn searches(json: &[u8]) -> Result<Vec<Search>, Refusal> {
    read(json, Drops::Refuse).map(|(searches, _)| searches)
}

/// The searches of the record `json`, in its order, a pass that lost
/// points read as `drops` says; and the searches a pass's end cut off.
///
/// # Errors
///
/// As [`searches`]; a pass that lost points only under [`Drops::Refuse`].
pub fn read(json: &[u8], drops: Drops) -> Result<(Vec<Search>, usize), Refusal> {
    let passes: Vec<Pass> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    let mut searches = Vec::new();
    let mut cut: usize = 0;
    for Pass {
        pass,
        dropped,
        points,
    } in passes
    {
        if dropped != 0 && drops == Drops::Refuse {
            return Err(Refusal::Dropped { pass, dropped });
        }
        let mut open: Option<Open> = None;
        for point in points {
            match point {
                Point::RxSearch { bank, index, radio } => {
                    if open.is_some() {
                        return Err(Refusal::Unended { pass });
                    }
                    let bank = match bank.as_str() {
                        "shared" => Bank::Shared,
                        "wifi" => Bank::Wifi,
                        _ => return Err(Refusal::Bank { pass, bank }),
                    };
                    open = Some(Open {
                        bank,
                        index,
                        stage: if radio { Stage::Radio } else { Stage::Baseband },
                        rounds: Vec::new(),
                    });
                }
                Point::RxCodes { i, q } => open
                    .as_mut()
                    .ok_or(Refusal::Outside { pass })?
                    .rounds
                    .push(Round {
                        codes: [i, q],
                        attempts: Vec::new(),
                    }),
                Point::RxAttempt { i, q, power } => open
                    .as_mut()
                    .and_then(|open| open.rounds.last_mut())
                    .ok_or(Refusal::Outside { pass })?
                    .attempts
                    .push(Attempt { i, q, power }),
                Point::RxEnd { converged, i, q } => {
                    // The search's owner gives it away at its end.
                    let done = open.take().ok_or(Refusal::Outside { pass })?;
                    if done.rounds.is_empty() {
                        return Err(Refusal::Unended { pass });
                    }
                    searches.push(Search {
                        pass,
                        bank: done.bank,
                        index: done.index,
                        stage: done.stage,
                        rounds: done.rounds,
                        end: [i, q],
                        converged,
                    });
                }
                Point::Other => {}
            }
        }
        if open.is_some() {
            if dropped == 0 {
                return Err(Refusal::Unended { pass });
            }
            cut = cut.saturating_add(1);
        }
    }
    Ok((searches, cut))
}

/// The power an estimate ends at once below.
const QUIET: i32 = 36;
/// The power an estimate ends below after [`AFTER`] attempts.
const SETTLED: i32 = 48;
const AFTER: usize = 3;
/// An estimate's attempts at most.
pub const ATTEMPTS: usize = 8;
/// The power an estimate that admitted no quiet attempt answers with.
pub const SENTINEL: i32 = 0x38;

/// How an estimate ended.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Ended {
    /// Its least power under 36.
    Quiet,
    /// Its least power under 48 after three attempts.
    Settled,
    /// Eight attempts, none quiet enough: the sentinel power.
    Exhausted,
}

/// One estimate: its attempts, the one it answers (the least power's) and
/// how it ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Estimate {
    pub attempts: usize,
    pub answer: Attempt,
    pub ended: Ended,
}

/// The estimate the powers of `attempts` make, each lower power admitted:
/// some only where the rule ends exactly at its last attempt.
fn estimate(attempts: &[Attempt]) -> Option<Estimate> {
    let mut least: Option<Attempt> = None;
    for (made, attempt) in attempts.iter().enumerate() {
        if least.is_none_or(|least| attempt.power < least.power) {
            least = Some(*attempt);
        }
        let made = made.saturating_add(1);
        let power = least.map_or(i32::MAX, |least| least.power);
        let ended = if power < QUIET {
            Some(Ended::Quiet)
        } else if made >= AFTER && power < SETTLED {
            Some(Ended::Settled)
        } else if made >= ATTEMPTS {
            Some(Ended::Exhausted)
        } else {
            None
        };
        if let Some(ended) = ended {
            if made != attempts.len() {
                return None;
            }
            let mut answer = least?;
            if ended == Ended::Exhausted {
                answer.power = SENTINEL;
            }
            return Some(Estimate {
                attempts: made,
                answer,
                ended,
            });
        }
    }
    None
}

/// The estimates of one round of `stage`, its attempts split by the
/// estimate's rule on their powers: none where no split or more than one
/// explains them (an attempt the record does not say was refused).
pub fn estimates(stage: Stage, attempts: &[Attempt]) -> Option<Vec<Estimate>> {
    match stage {
        Stage::Radio => estimate(attempts).map(|one| vec![one]),
        Stage::Baseband => {
            let mut found = None;
            for at in 1..attempts.len() {
                let (low, high) = attempts.split_at(at);
                if let (Some(low), Some(high)) = (estimate(low), estimate(high)) {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(vec![low, high]);
                }
            }
            found
        }
    }
}

/// What a round observes: the offset on each component and the power the
/// rule weighs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observed {
    pub offset: [i32; 2],
    pub power: i32,
}

/// What `stage`'s round of `estimates` observes: the radio's estimate,
/// or the baseband's high level less its low with the greater power.
pub fn observed(stage: Stage, estimates: &[Estimate]) -> Option<Observed> {
    match (stage, estimates) {
        (Stage::Radio, [one]) => Some(Observed {
            offset: [one.answer.i, one.answer.q],
            power: one.answer.power,
        }),
        (Stage::Baseband, [low, high]) => Some(Observed {
            offset: [
                high.answer.i.saturating_sub(low.answer.i),
                high.answer.q.saturating_sub(low.answer.q),
            ],
            power: high.answer.power.max(low.answer.power),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
