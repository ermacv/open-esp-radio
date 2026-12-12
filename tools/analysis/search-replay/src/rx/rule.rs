//! The vendor's step: what a round's observation moves the word by, and
//! when the search ends. A radio stage's threshold and shift follow the
//! population of the gain's six low control bits, which the record does
//! not hold: [`populations`] finds, for each gain, the least population
//! with which every recorded search of it replays.
//!
//! SOURCE: the PHY crate's receive DC calibration, which states the
//! vendor's step from its library: `rx_dc_calibration_correction`, the
//! policy's `accept` (thresholds, shifts, the power of 45 and 46, the
//! five-code bound, the rounds) and `calibration_threshold`; and of the
//! estimate (`QUIET`, `SETTLED`, `ATTEMPTS`, `SENTINEL` in `rx`),
//! `rx_dc_minimum`'s policy.

use std::collections::BTreeMap;

use super::{Bank, Observed, Search, Stage, estimates, observed};

/// The greatest code of a component: nine bits.
const GREATEST: i32 = 511;
/// The power a converged round stays under.
const CONVERGED_POWER: i32 = 46;
/// The baseband's power at which a round corrects nothing.
const UNCORRECTED_POWER: i32 = 45;
/// The Wi-Fi baseband's greatest correction above its second gain.
const WIFI_CORRECTION: i32 = 5;
/// The greatest population of six bits.
const POPULATIONS: u8 = 6;

/// The step's parameters for one search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rule {
    pub stage: Stage,
    pub bank: Bank,
    pub index: u8,
    /// The radio stage's population of the gain's six low control bits;
    /// the baseband does not read it.
    pub population: u8,
}

/// What a round decides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// Both components under the threshold and the power low: the word
    /// stays.
    Converged,
    /// The next round's word.
    Next([u16; 2]),
}

impl Rule {
    /// The rule of `search` with `population`.
    pub const fn of(search: &Search, population: u8) -> Self {
        Self {
            stage: search.stage,
            bank: search.bank,
            index: search.index,
            population,
        }
    }

    /// The offset under which a component needs no correction.
    pub fn threshold(self) -> i32 {
        match (self.stage, self.bank) {
            (Stage::Radio, _) => i32::from(self.population)
                .saturating_mul(2)
                .saturating_add(1),
            (Stage::Baseband, Bank::Shared) => 25,
            (Stage::Baseband, Bank::Wifi) => 3,
        }
    }

    /// The right shift from an offset to a correction.
    pub fn shift(self) -> u32 {
        match (self.stage, self.bank) {
            (Stage::Radio, _) => u32::from(self.population.max(2).saturating_sub(2)),
            (Stage::Baseband, Bank::Shared) => 5,
            (Stage::Baseband, Bank::Wifi) => 2,
        }
    }

    /// The rounds a search makes at most.
    pub const fn rounds(self) -> usize {
        match self.stage {
            Stage::Radio => 8,
            Stage::Baseband => 12,
        }
    }

    /// Whether `observed` ends the search.
    pub fn converged(self, observed: Observed) -> bool {
        let threshold = self.threshold();
        observed
            .offset
            .iter()
            .all(|offset| offset.saturating_abs() <= threshold)
            && observed.power < CONVERGED_POWER
    }

    /// The round at `codes` that observed `observed`: the search ends, or
    /// the word the next round forces.
    pub fn step(self, codes: [u16; 2], observed: Observed) -> Step {
        if self.converged(observed) {
            return Step::Converged;
        }
        let threshold = self.threshold();
        let shift = self.shift();
        let mut next = codes;
        for (code, offset) in next.iter_mut().zip(observed.offset) {
            if offset.saturating_abs() <= threshold {
                continue;
            }
            let mut correction = offset.checked_shr(shift).unwrap_or(0);
            if self.stage == Stage::Baseband {
                if observed.power >= UNCORRECTED_POWER {
                    correction = 0;
                }
                if self.bank == Bank::Wifi && self.index > 1 {
                    correction = correction.clamp(-WIFI_CORRECTION, WIFI_CORRECTION);
                }
            }
            let moved = i32::from(*code)
                .saturating_sub(correction)
                .clamp(0, GREATEST);
            *code = u16::try_from(moved).unwrap_or(*code);
        }
        Step::Next(next)
    }
}

/// Where a recorded search parts from the rule's replay of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Departure {
    /// A round's attempts no estimate's split explains.
    Unexplained { round: usize },
    /// The rule asks another word than the record's next round.
    Word { round: usize },
    /// The rule ends where the record goes on, or goes on where it ends.
    End { round: usize },
    /// The record ends at another word than its last round's.
    EndWord,
}

/// The rule's replay of `search`: none where it makes every recorded
/// round and ends where the record does, at its word.
///
/// # Errors
///
/// The first [`Departure`].
pub fn replay(rule: Rule, search: &Search) -> Result<(), Departure> {
    let last = search.rounds.len().saturating_sub(1);
    for (round, recorded) in search.rounds.iter().enumerate() {
        let made = estimates(search.stage, &recorded.attempts)
            .and_then(|made| observed(search.stage, &made))
            .ok_or(Departure::Unexplained { round })?;
        let final_round = round.saturating_add(1) >= rule.rounds();
        match (rule.step(recorded.codes, made), round == last) {
            (Step::Converged, true) => {
                return if search.end == recorded.codes {
                    Ok(())
                } else {
                    Err(Departure::EndWord)
                };
            }
            (Step::Next(_), true) if final_round => {
                return Ok(());
            }
            (Step::Converged, false) | (Step::Next(_), true) => {
                return Err(Departure::End { round });
            }
            (Step::Next(next), false) => {
                let following = search.rounds.get(round.saturating_add(1));
                if following.is_none_or(|following| following.codes != next) {
                    return Err(Departure::Word { round });
                }
            }
        }
    }
    Err(Departure::End { round: last })
}

/// What the records say of each radio gain's population.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Population {
    /// The least population with which every search of the gain replays,
    /// and the count of populations that do.
    Least { population: u8, consistent: u8 },
    /// No population replays every search of the gain.
    None,
}

/// Each radio gain's population, by its index, over `searches`; the
/// searches whose rounds no split explains are left out.
pub fn populations(searches: &[Search]) -> BTreeMap<u8, Population> {
    let mut consistent: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    for search in searches
        .iter()
        .filter(|search| search.stage == Stage::Radio)
    {
        let replays = |population| replay(Rule::of(search, population), search);
        if (0..=POPULATIONS)
            .any(|population| matches!(replays(population), Err(Departure::Unexplained { .. })))
        {
            continue;
        }
        let these: Vec<u8> = (0..=POPULATIONS)
            .filter(|&population| replays(population).is_ok())
            .collect();
        consistent
            .entry(search.index)
            .and_modify(|kept| kept.retain(|population| these.contains(population)))
            .or_insert(these);
    }
    consistent
        .into_iter()
        .map(|(index, kept)| {
            let population =
                kept.first()
                    .map_or(Population::None, |&population| Population::Least {
                        population,
                        consistent: u8::try_from(kept.len()).unwrap_or(u8::MAX),
                    });
            (index, population)
        })
        .collect()
}

/// The rule of `search` under `populations`: the radio's population its
/// gain's least; none for a radio gain no population replays.
pub fn rule_of(search: &Search, populations: &BTreeMap<u8, Population>) -> Option<Rule> {
    match search.stage {
        Stage::Baseband => Some(Rule::of(search, 0)),
        Stage::Radio => match populations.get(&search.index)? {
            Population::Least { population, .. } => Some(Rule::of(search, *population)),
            Population::None => None,
        },
    }
}

#[cfg(test)]
mod tests;
