//! The data the strict code of hardware handlers and of the terminal path
//! reaches, moved into SRAM by its whole input sections.
//!
//! An address the code reaches is placed in the input section that holds
//! it: a symbol of the linked ELF names it, and the object that defines the
//! symbol says where in its section the symbol lies. A section the link
//! keeps whole starts at the symbol's address less that offset; a
//! mergeable one is placed only by the symbol's own extent. A merged block
//! of small statics is one section and moves whole; an anonymous constant
//! has a section of its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use oer_tools_analysis_riscv_decode::{Address, Image, Offset};

use super::{Fill, InputSection, Pieces, script_name};
use crate::Result;

/// An address the strict code reaches, with the names of the functions
/// that reach it.
#[derive(Debug)]
pub(crate) struct Reached {
    pub(crate) address: Address<Image>,
    pub(crate) functions: BTreeSet<String>,
}

/// A symbol of the linked ELF.
#[derive(Debug)]
pub(crate) struct LinkedSymbol {
    pub(crate) name: String,
    pub(crate) address: Address<Image>,
    pub(crate) size: Offset,
}

/// The named symbols of the linked ELF `elf`, mapping symbols left out.
pub(crate) fn linked_symbols(elf: &[u8]) -> Result<Vec<LinkedSymbol>> {
    oer_tools_analysis_elf::Executable::read(elf)?
        .symbols()
        .filter(|symbol| {
            !symbol.name.is_empty()
                && !oer_tools_analysis_riscv_program::mapping::is_mapping_symbol(
                    symbol.name.as_bytes(),
                )
        })
        .map(|symbol| {
            Ok(LinkedSymbol {
                name: symbol.name.to_owned(),
                address: Address::of_field("symbol address", symbol.address)?,
                size: Offset::of_field("symbol size", symbol.size)?,
            })
        })
        .collect()
}

/// One input section of data moved whole into SRAM.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedObject {
    pub file: String,
    pub section: String,
    pub section_index: usize,
    pub fill: Fill,
    /// The bytes of every input section of the file with this name: LLD's
    /// file and section selector moves them all.
    pub section_bytes: u64,
    /// The symbols the moved sections define.
    pub symbols: Vec<String>,
    /// The functions whose strict code reaches it.
    pub reached_by: Vec<String>,
}

/// An address the strict code reaches that no input section holds: it
/// stays where the link put it.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Unplaced {
    pub address: u64,
    pub reached_by: Vec<String>,
}

/// The data selection: what moves and what no section holds.
#[derive(Debug)]
pub(crate) struct Selection {
    pub(crate) objects: Vec<PlacedObject>,
    pub(crate) unplaced: Vec<Unplaced>,
}

/// The input sections of `data` that hold each address of `reached`, by
/// the linked ELF's `symbols`. Two sections that both hold one address is
/// an error: the link would place the address in one of them, and which is
/// not known.
pub(crate) fn select(
    reached: &[Reached],
    symbols: &[LinkedSymbol],
    data: &[InputSection],
) -> Result<Selection> {
    let mut defined: BTreeMap<&str, Vec<(usize, u64, Offset)>> = BTreeMap::new();
    for (position, section) in data.iter().enumerate() {
        for symbol in &section.symbols {
            defined.entry(symbol.name.as_str()).or_default().push((
                position,
                symbol.offset,
                symbol.size,
            ));
        }
    }
    // Each moved group, by its file and its section name, with the
    // functions that reach it.
    let mut groups: BTreeMap<(&str, &str), (usize, BTreeSet<String>)> = BTreeMap::new();
    let mut unplaced = Vec::new();
    for reach in reached {
        let mut holders = BTreeSet::new();
        for symbol in symbols {
            let Some(definitions) = defined.get(symbol.name.as_str()) else {
                continue;
            };
            for &(position, offset, size) in definitions {
                let Some(section) = data.get(position) else {
                    continue;
                };
                let (start, length) = match section.pieces {
                    Pieces::Whole => match symbol
                        .address
                        .checked_sub_offset(Offset::of_field("symbol offset", offset)?)
                    {
                        Some(start) => (start, section.size),
                        None => continue,
                    },
                    Pieces::Merged => (symbol.address, size.max(symbol.size)),
                };
                if reach
                    .address
                    .checked_sub(start)
                    .is_some_and(|into| into < length)
                {
                    holders.insert(position);
                }
            }
        }
        let mut holders = holders
            .into_iter()
            .filter_map(|position| data.get(position));
        match (holders.next(), holders.next()) {
            (None, _) => unplaced.push(Unplaced {
                address: u64::from(reach.address.get()),
                reached_by: reach.functions.iter().cloned().collect(),
            }),
            (Some(section), None) => {
                let (_, functions) = groups
                    .entry((section.file.as_str(), section.name.as_str()))
                    .or_insert_with(|| (section.index.get(), BTreeSet::new()));
                functions.extend(reach.functions.iter().cloned());
            }
            (Some(first), Some(second)) => {
                return Err(format!(
                    "address {:#x} lies in two input sections, `{}`({}) and `{}`({}); \
                     which one the link places it in is not known",
                    reach.address, first.file, first.name, second.file, second.name
                )
                .into());
            }
        }
    }
    let mut objects = Vec::new();
    for ((file, name), (index, functions)) in groups {
        script_name(name, name, false)?;
        script_name(file, name, true)?;
        // ELF can hold several input sections of one name: the selector
        // moves them all, so all are counted.
        let group: Vec<_> = data
            .iter()
            .filter(|section| section.file == file && section.name == name)
            .collect();
        let fills: BTreeSet<_> = group.iter().map(|section| section.fill).collect();
        let [fill] = fills.into_iter().collect::<Vec<_>>()[..] else {
            return Err(format!(
                "the input sections `{file}`({name}) are both zero-filled and not: \
                 one selector cannot move them into one output section"
            )
            .into());
        };
        let section_bytes = group.iter().try_fold(0_u64, |total, section| {
            total
                .checked_add(u64::from(section.size.get()))
                .ok_or("strict data section size overflow")
        })?;
        objects.push(PlacedObject {
            file: file.to_owned(),
            section: name.to_owned(),
            section_index: index,
            fill,
            section_bytes,
            symbols: group
                .iter()
                .flat_map(|section| &section.symbols)
                .map(|symbol| symbol.name.clone())
                .collect(),
            reached_by: functions.into_iter().collect(),
        });
    }
    Ok(Selection { objects, unplaced })
}

#[cfg(test)]
mod tests;
