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
//!   function, but for one that names a bound of the image's layout.
//! - The sweep read every instruction of that function: no encoding it
//!   could not decode or that is outside the image's set.
//!
//! No dispatch has to be recognised: which instructions a compiler reads a
//! table with is its choice. A function that makes the address of a table
//! that holds is one with a `match` of its own ([`switches`]): its open plain
//! jump may be that `match`, whose arms lie in the function.

use std::collections::BTreeSet;

use oer_analysis_elf::LinkedSymbol;
use oer_analysis_riscv_model::Work;
use oer_analysis_riscv_program::facts::ImageFacts;
use oer_analysis_riscv_program::rv32::Role;
use oer_portable_values_address_space::{Address, Image};

use crate::{Analysis, FunctionFacts, Reason, Resolutions, TransferKind};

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
    /// completing a high part, nor the name of a layout's bound), as the relocation's address and the
    /// address made.
    pub made: Vec<(Address<Image>, Address<Image>)>,
}

/// The view of `image`'s labelled tables.
pub fn view(image: &ImageFacts<'_>, control: &mut Work) -> oer_analysis_riscv_model::Result<View> {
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
        if let (Ok(at), Some(value)) = (
            Address::of_field("relocation offset", address_use.relocation.at),
            address_use.value.canonical().map(Address::new),
        ) && makes_an_address(address_use.role, address_use.symbol.as_ref(), value)
        {
            made.push((at, value));
        }
    }
    Ok(View { tables, made })
}

/// Whether a use of `role` that names `symbol` makes `value` as the address of what lies there. The
/// low part that completes a high one does not. Nor does the name of a bound of the image's layout,
/// at its own address: a table that lies first in a region has the address of the region's start,
/// which the region's copy makes and by which nobody dispatches. What names the table, its section,
/// a place behind a bound or nothing known does.
fn makes_an_address(role: Role, symbol: Option<&LinkedSymbol<'_>>, value: Address<Image>) -> bool {
    let is_a_bound = symbol.is_some_and(|symbol| {
        symbol.defined
            && crate::classes::names_a_bound(symbol)
            && symbol.address == u64::from(value.get())
    });
    !matches!(role, Role::Hint | Role::PcRelativeLow | Role::AbsoluteLow) && !is_a_bound
}

/// The refusals of the tables of `view` over `analysis`.
pub fn resolutions(view: &View, analysis: &Analysis) -> Resolutions {
    let mut resolutions = Resolutions::new();
    for table in &view.tables {
        if let Err(failure) = function_of(table, view, analysis) {
            resolutions.refuse_every_bound(
                Reason::JumpTable,
                format!("the jump table at {:#010x}: {failure}", table.start),
            );
        }
    }
    resolutions
}

/// The open plain jumps that may be the `match` of their own function: those
/// of a function that makes the address of a table whose words all lie in it.
/// A jump that links is a call and none.
pub fn switches(view: &View, analysis: &Analysis) -> BTreeSet<Address<Image>> {
    let mut switches = BTreeSet::new();
    for table in &view.tables {
        let Ok(function) = function_of(table, view, analysis) else {
            continue;
        };
        if !view.made.iter().any(|&(_, value)| table.holds(value)) {
            continue;
        }
        let facts = &analysis.functions[&function];
        switches.extend(
            facts
                .transfers
                .iter()
                .filter(|transfer| transfer.target.is_none() && transfer.kind == TransferKind::Tail)
                .map(|transfer| transfer.site),
        );
    }
    switches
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

/// The function whose table `table` is, by its entry, or what the table fails.
fn function_of(table: &Table, view: &View, analysis: &Analysis) -> Result<Address<Image>, String> {
    let Some(words) = &table.words else {
        return Err("its words are not the image's read-only words".to_owned());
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
            return Err(format!(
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
        return Err(format!(
            "its address is made at {outside:#010x}, outside {}",
            label(analysis, function)
        ));
    }
    if let Some(&(site, _)) = facts
        .holes
        .iter()
        .find(|(_, reason)| matches!(reason, Reason::Undecoded | Reason::OutsideSet { .. }))
    {
        return Err(format!(
            "the sweep of {} does not read the instruction at {site:#010x}",
            label(analysis, function)
        ));
    }
    Ok(function)
}

#[cfg(test)]
mod tests;
