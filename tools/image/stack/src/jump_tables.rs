//! A compiler's jump tables, placed by their structure (`tasks/625`).
//!
//! A table the compiler labels (`.LJTI`) is read by the dispatch of its own
//! function and by nothing else: no source expression names it, so only
//! the compiler can read it. That is a premise of every bound, as the
//! psABI's preserved registers are, not an assumption a bound names. What
//! the image itself shows is checked here, and a table that fails any of
//! it refuses every bound ([`Reason::JumpTable`]), by name of what failed:
//!
//! - its words are the image's read-only words, each an address inside one
//!   function, the same for every word;
//! - every site that makes an address inside the table lies in that
//!   function;
//! - that function's control-flow graph is complete;
//! - each such site is followed, with no merge of paths between, by a
//!   dispatch through the table the sweep resolves
//!   ([`crate::TableDispatch`]).

use std::collections::{BTreeMap, BTreeSet};

use oer_tools_analysis_riscv_model::{Result, Work};
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use oer_tools_analysis_riscv_program::rv32::Role;

use crate::{Analysis, FunctionFacts, Reason, Refused, Resolutions};

/// One labelled table: its start and its words, or `None` where they are
/// not the image's read-only words.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    pub start: u32,
    pub words: Option<Vec<u32>>,
}

/// What the check reads of an image.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct View {
    pub tables: Vec<Table>,
    /// Every use that makes an address (not a hint, nor the low part
    /// completing a high part), as the relocation's address and the
    /// address made.
    pub made: Vec<(u32, u32)>,
}

/// The view of `image`'s labelled tables.
pub fn view(image: &ImageFacts<'_>, control: &mut Work) -> Result<View> {
    let mut tables = Vec::new();
    for start in image.jump_table_starts() {
        tables.push(Table {
            start,
            words: crate::image::jump_table(image, start, control)?,
        });
    }
    let mut made = Vec::new();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        if matches!(
            address_use.role,
            Role::Hint | Role::PcRelativeLow | Role::AbsoluteLow
        ) {
            continue;
        }
        if let (Ok(at), Some(value)) = (
            u32::try_from(address_use.relocation.at),
            address_use.value.canonical(),
        ) {
            made.push((at, value));
        }
    }
    Ok(View { tables, made })
}

/// The refusals of the tables of `view` over `analysis`.
pub fn resolutions(view: &View, analysis: &Analysis) -> Resolutions {
    let mut resolutions = Resolutions::new();
    for table in &view.tables {
        if let Some(failure) = failure(table, view, analysis) {
            resolutions.refuse_every_bound(Refused {
                // A refusal of the image, at 0, which a report names by its detail.
                at: 0,
                reason: Reason::JumpTable,
                detail: format!("the jump table at {:#010x}: {failure}", table.start),
            });
        }
    }
    resolutions
}

/// The function that holds `address`, by its entry.
fn holder(analysis: &Analysis, address: u32) -> Option<(u32, &FunctionFacts)> {
    let (&entry, facts) = analysis.functions.range(..=address).next_back()?;
    (u64::from(address) < u64::from(entry) + u64::from(facts.function.size))
        .then_some((entry, facts))
}

/// Whether `address` is one of `table`'s words.
fn inside(table: &Table, words: &[u32], address: u32) -> bool {
    address >= table.start
        && usize::try_from((address - table.start) / 4).is_ok_and(|index| index < words.len())
}

fn label(analysis: &Analysis, entry: u32) -> String {
    analysis
        .functions
        .get(&entry)
        .and_then(|facts| facts.function.names.first())
        .map_or_else(|| format!("{entry:#010x}"), |name| format!("`{name}`"))
}

/// What `table` fails, if anything.
fn failure(table: &Table, view: &View, analysis: &Analysis) -> Option<String> {
    let Some(words) = &table.words else {
        return Some("its words are not the image's read-only words".to_owned());
    };
    let held: Vec<Option<(u32, &FunctionFacts)>> =
        words.iter().map(|&word| holder(analysis, word)).collect();
    let holders: BTreeSet<Option<u32>> = held
        .iter()
        .map(|found| found.map(|(entry, _)| entry))
        .collect();
    let (function, facts) = match (held.first(), holders.len()) {
        (Some(&Some(found)), 1) => found,
        _ => {
            let named: Vec<String> = holders
                .iter()
                .map(|holder| {
                    holder.map_or_else(|| "no function".to_owned(), |entry| label(analysis, entry))
                })
                .collect();
            return Some(format!(
                "its words lie not in one function but in {}",
                if named.is_empty() {
                    "none".to_owned()
                } else {
                    named.join(", ")
                }
            ));
        }
    };
    let sites: Vec<u32> = view
        .made
        .iter()
        .filter(|&&(_, value)| inside(table, words, value))
        .map(|&(at, _)| at)
        .collect();
    if let Some(&outside) = sites
        .iter()
        .find(|&&site| holder(analysis, site).map(|(entry, _)| entry) != Some(function))
    {
        return Some(format!(
            "its address is made at {outside:#010x}, outside {}",
            label(analysis, function)
        ));
    }
    if !facts.complete {
        return Some(format!(
            "the control-flow graph of {} is not complete",
            label(analysis, function)
        ));
    }
    let dispatched: BTreeMap<u32, u32> = facts
        .jump_tables
        .iter()
        .filter(|dispatch| dispatch.table == table.start)
        .map(|dispatch| (dispatch.made, dispatch.site))
        .collect();
    sites
        .iter()
        .find(|site| !dispatched.contains_key(site))
        .map(|site| {
            format!(
                "its address made at {site:#010x} is followed by no dispatch the sweep resolves"
            )
        })
}

#[cfg(test)]
mod tests;
