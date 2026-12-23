//! A compiler's jump tables, placed by their structure.
//!
//! **Trusted:** a table the compiler labels (`.LJTI`) is read by the
//! dispatch of its own function and by nothing else, and the address its
//! function makes goes to that dispatch alone: no source expression names
//! the table, so only the compiler can read it. That is a premise of every
//! bound, as the psABI's preserved registers are, not an assumption a
//! bound names.
//!
//! **Checked**, from the image: a table that fails any of these refuses
//! every bound ([`Reason::JumpTable`]), by name of what failed.
//! - Its words are the image's read-only words, each an address inside one
//!   function, the same for every word.
//! - Every relocation that makes an address inside the table lies in that
//!   function.
//! - The sweep read every instruction of that function: no encoding it
//!   could not decode or that is outside the image's set.
//! - That function has a dispatch through the table whose base is exactly
//!   its address: a constant of the sweep's linear facts
//!   ([`crate::TableDispatch`]) or the value analysis's exact base of the
//!   dispatch ([`crate::FunctionFacts::table_bases`]); or it has a
//!   dispatch whose base neither knows, a jump through a loaded word that
//!   stays unresolved. That jump is a hole of its own, which refuses every
//!   bound through the function; the table is then not refused for it. A
//!   compiler makes one where it carries the entry's address out of a loop
//!   in a stack slot, with an index the analysis does not know.

use std::collections::BTreeSet;

use oer_analysis_riscv_model::{Result, Work};
use oer_analysis_riscv_program::facts::ImageFacts;
use oer_analysis_riscv_program::rv32::Role;
use oer_portable_values_address_space::{Address, Image};

use crate::{Analysis, FunctionFacts, Reason, Resolutions, TargetSource, TransferKind};

/// One labelled table: its start and its words, or `None` where they are
/// not the image's read-only words.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    pub start: Address<Image>,
    /// The words, as the image holds them.
    pub words: Option<Vec<u32>>,
}

impl Table {
    /// Whether `address` lies in one of its words.
    pub fn holds(&self, address: Address<Image>) -> bool {
        self.words
            .as_ref()
            .is_some_and(|words| inside(self, words, address))
    }
}

/// What the check reads of an image.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct View {
    pub tables: Vec<Table>,
    /// Every use that makes an address (not a hint, nor the low part
    /// completing a high part), as the relocation's address and the
    /// address made.
    pub made: Vec<(Address<Image>, Address<Image>)>,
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
            Address::of_field("relocation offset", address_use.relocation.at),
            address_use.value.canonical().map(Address::new),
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
            resolutions.refuse_every_bound(
                Reason::JumpTable,
                format!("the jump table at {:#010x}: {failure}", table.start),
            );
        }
    }
    resolutions
}

/// The function that holds `address`, by its entry.
fn holder(
    analysis: &Analysis,
    address: Address<Image>,
) -> Option<(Address<Image>, &FunctionFacts)> {
    let (&entry, facts) = analysis.functions.range(..=address).next_back()?;
    crate::inside(&facts.function, address).then_some((entry, facts))
}

/// Whether `address` is one of `table`'s words.
fn inside(table: &Table, words: &[u32], address: Address<Image>) -> bool {
    address
        .checked_sub(table.start)
        .and_then(|offset| usize::try_from(offset.get() / 4).ok())
        .is_some_and(|index| index < words.len())
}

fn label(analysis: &Analysis, entry: Address<Image>) -> String {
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
    // Each word is an address where it is read as one.
    let held: Vec<Option<(Address<Image>, &FunctionFacts)>> = words
        .iter()
        .map(|&word| holder(analysis, Address::new(word)))
        .collect();
    let holders: BTreeSet<Option<Address<Image>>> = held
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
    let sites: Vec<Address<Image>> = view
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
    if let Some(&(site, _)) = facts
        .holes
        .iter()
        .find(|(_, reason)| matches!(reason, Reason::Undecoded | Reason::OutsideSet { .. }))
    {
        return Some(format!(
            "the sweep of {} does not read the instruction at {site:#010x}",
            label(analysis, function)
        ));
    }
    let dispatched = facts
        .jump_tables
        .iter()
        .any(|dispatch| dispatch.table == table.start)
        || facts.table_bases.values().any(|&base| base == table.start)
        || facts.transfers.iter().any(|transfer| {
            transfer.target.is_none()
                && transfer.kind == TransferKind::Tail
                && transfer.source == Some(TargetSource::Memory)
        });
    (!dispatched).then(|| {
        format!(
            "{} has no dispatch through it whose base is exactly its address, nor an \
             unresolved jump through a loaded word",
            label(analysis, function)
        )
    })
}

#[cfg(test)]
mod tests;
