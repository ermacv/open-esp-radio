//! The searches that did not converge: how many a record holds, stage by
//! stage, and for each the word it left against the words the same gain
//! ended at in every record read.

use std::collections::{BTreeMap, BTreeSet};

use super::{Bank, Search, Stage};

/// One record read: its label, its searches, and the searches a pass's
/// end cut off.
pub struct Record<'r> {
    pub label: &'r str,
    pub searches: &'r [Search],
    pub cut: usize,
}

/// A gain: its stage, its bank and its index.
type Gain = (Stage, Bank, u8);

const fn gain(search: &Search) -> Gain {
    (search.stage, search.bank, search.index)
}

const fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Radio => "radio",
        Stage::Baseband => "baseband",
    }
}

const fn bank_name(bank: Bank) -> &'static str {
    match bank {
        Bank::Shared => "shared",
        Bank::Wifi => "Wi-Fi",
    }
}

fn word([i, q]: [u16; 2]) -> String {
    format!("({i}, {q})")
}

/// The words `gain`'s converged searches in `searches` ended at, each with
/// its count, but those of `except`'s pass where `except` names one.
fn ended(searches: &[Search], gain: Gain, except: Option<u32>) -> String {
    let mut words: BTreeMap<[u16; 2], usize> = BTreeMap::new();
    for search in searches {
        if self::gain(search) != gain || !search.converged || Some(search.pass) == except {
            continue;
        }
        let count = words.entry(search.end).or_default();
        *count = count.saturating_add(1);
    }
    if words.is_empty() {
        return "none".to_owned();
    }
    words
        .iter()
        .map(|(&end, count)| format!("{} x{count}", word(end)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The tables of `records`.
pub fn report(records: &[Record<'_>]) -> String {
    let mut out = String::from(
        "| record | stage | passes | searches | not converged | searches a pass's end cut off |\n|---|---|---|---|---|---|\n",
    );
    for record in records {
        let passes = record
            .searches
            .iter()
            .map(|search| search.pass)
            .collect::<BTreeSet<_>>()
            .len();
        for stage in [Stage::Radio, Stage::Baseband] {
            let these: Vec<&Search> = record
                .searches
                .iter()
                .filter(|search| search.stage == stage)
                .collect();
            let missed = these.iter().filter(|search| !search.converged).count();
            out.push_str(&format!(
                "| {} | {} | {passes} | {} | {missed} | {} |\n",
                record.label,
                stage_name(stage),
                these.len(),
                record.cut,
            ));
        }
    }
    out.push_str(
        "\n| record | pass | gain | rounds | started at | left at | the gain's converged ends, this record's other passes | ...in each other record |\n|---|---|---|---|---|---|---|---|\n",
    );
    for record in records {
        for search in record.searches.iter().filter(|search| !search.converged) {
            let (stage, bank, index) = gain(search);
            let others: Vec<String> = records
                .iter()
                .filter(|other| other.label != record.label)
                .map(|other| {
                    format!(
                        "{}: {}",
                        other.label,
                        ended(other.searches, gain(search), None)
                    )
                })
                .collect();
            out.push_str(&format!(
                "| {} | {} | {} {} {index} | {} | {} | {} | {} | {} |\n",
                record.label,
                search.pass,
                stage_name(stage),
                bank_name(bank),
                search.rounds.len(),
                search
                    .rounds
                    .first()
                    .map_or_else(|| "-".to_owned(), |round| word(round.codes)),
                word(search.end),
                ended(record.searches, gain(search), Some(search.pass)),
                others.join("; "),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests;
