//! The declared roots (`oer_chips_family_facts::generate::roots`) and the
//! layout's bounds (`generate::layout_bounds`), checked against an image.
//!
//! A root is checked where its kind says the image installs it:
//! - a stage's entry is the ELF's entry point;
//! - an exception entry's address is made by a relocation inside its stage's
//!   entry, which installs it in `mtvec`;
//! - a vector entry is its line's word of its hart's vector table;
//! - a handler's address is made inside its line's vector entry, which calls
//!   it;
//! - a secondary hart's entry's address is made by the image's code, which
//!   writes it to the hart's boot word;
//! - a secondary hart's fault entry's address is made inside that hart's
//!   entry, which installs it in `mtvec`.
//!
//! Every root is a function start of the image. A root every image links
//! and the image lacks refuses; a secondary hart's entries are linked
//! together or not at all. A refusal names every root that fails and why.

use std::collections::BTreeMap;

use oer_chips_family_facts::generate::{Presence, Root, RootKind};
use oer_tools_analysis_elf::Elf;

use crate::Result;

/// What the check reads of an image.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct View {
    /// Every name of every function, with the function's start and end.
    pub functions: BTreeMap<String, (u32, u32)>,
    /// Every defined symbol's address, for the layout's bounds.
    pub symbols: BTreeMap<String, u32>,
    /// The ELF's entry point.
    pub entry: u64,
    /// The address each relocation of a code section makes, with the
    /// address it patches: `(at, target)`.
    pub references: Vec<(u32, u32)>,
    /// The vector table's words, hart after hart, where the image has one.
    pub vector_words: Vec<u32>,
}

impl View {
    /// The view of `elf`, whose vector table is `vector_table` with `words`
    /// words, where the stage has one.
    pub fn of(elf: &Elf<'_>, vector_table: Option<(&str, u32)>) -> Result<Self> {
        let mut functions = BTreeMap::new();
        for function in elf.functions()? {
            let end = function.address.saturating_add(function.size);
            for name in function.names {
                functions.insert(name, (function.address, end));
            }
        }
        let mut symbols = BTreeMap::new();
        for symbol in elf.symbols() {
            if symbol.defined {
                symbols
                    .entry(symbol.name.to_owned())
                    .or_insert(u32::try_from(symbol.address)?);
            }
        }
        let mut references = Vec::new();
        let code: Vec<usize> = elf
            .sections()
            .filter(|section| section.executable)
            .map(|section| section.index)
            .collect();
        for index in code {
            for relocation in elf.relocations(index)? {
                let Ok(target) = elf.target_address(&relocation) else {
                    continue;
                };
                // A target outside 32 bits is no address of this image.
                if let (Ok(at), Ok(target)) = (u32::try_from(relocation.at), u32::try_from(target))
                {
                    references.push((at, target));
                }
            }
        }
        let mut vector_words = Vec::new();
        if let Some((name, words)) = vector_table {
            let start = elf
                .address(name)
                .ok_or_else(|| format!("the image has no vector table `{name}`"))?;
            let section = elf
                .sections()
                .find(|section| section.contains(start))
                .ok_or_else(|| format!("the vector table `{name}` lies in no section"))?;
            for word in 0..u64::from(words) {
                let address = start + 4 * word;
                vector_words.push(section.word(address).ok_or_else(|| {
                    format!("the vector table `{name}` has no word at {address:#010x}")
                })?);
            }
        }
        Ok(Self {
            functions,
            symbols,
            entry: elf.entry(),
            references,
            vector_words,
        })
    }

    /// Whether a relocation inside `[start, end)` makes `target`; any code
    /// relocation where `within` is `None`.
    fn makes(&self, target: u32, within: Option<(u32, u32)>) -> bool {
        self.references.iter().any(|&(at, made)| {
            made == target && within.is_none_or(|(start, end)| start <= at && at < end)
        })
    }
}

/// A root the image installs where its kind says.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checked {
    pub symbol: String,
    pub kind: RootKind,
    pub address: u32,
}

/// The roots and bounds an image was checked to hold.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Checks {
    pub roots: Vec<Checked>,
    /// The layout's bounds and their addresses.
    pub bounds: Vec<(String, u32)>,
}

impl Checks {
    /// The address of the root of `kind`, where the image has it.
    pub fn address(&self, kind: RootKind) -> Option<u32> {
        self.roots
            .iter()
            .find(|root| root.kind == kind)
            .map(|root| root.address)
    }
}

/// Check `roots` and `bounds` against `view`, whose vector table has
/// `slots` words a hart.
pub fn check(view: &View, roots: &[Root], bounds: &[String], slots: u32) -> Result<Checks> {
    let range = |kind: RootKind| {
        roots
            .iter()
            .find(|root| root.kind == kind)
            .and_then(|root| view.functions.get(&root.symbol).copied())
    };
    let mut failures = Vec::new();
    let mut checked = Vec::new();
    for root in roots {
        let Some(&(address, _)) = view.functions.get(&root.symbol) else {
            match (root.presence, root.kind) {
                (Presence::Required, _) => {
                    failures.push(format!("`{}` is not a function of the image", root.symbol));
                }
                // A secondary hart's entries are linked together or not at
                // all.
                (Presence::Linked, RootKind::SecondaryEntry { hart }) => {
                    if range(RootKind::SecondaryFault { hart }).is_some() {
                        failures.push(format!(
                            "`{}` is missing beside its hart's fault entry",
                            root.symbol
                        ));
                    }
                }
                (Presence::Linked, RootKind::SecondaryFault { hart }) => {
                    if range(RootKind::SecondaryEntry { hart }).is_some() {
                        failures.push(format!(
                            "`{}` is missing beside its hart's entry",
                            root.symbol
                        ));
                    }
                }
                (Presence::Linked, _) => {}
            }
            continue;
        };
        let installed = match root.kind {
            RootKind::StageEntry => view.entry == u64::from(address),
            RootKind::ExceptionEntry => {
                range(RootKind::StageEntry).is_some_and(|within| view.makes(address, Some(within)))
            }
            RootKind::VectorEntry { hart, line } => hart
                .checked_mul(slots)
                .and_then(|slot| slot.checked_add(line))
                .and_then(|slot| view.vector_words.get(usize::try_from(slot).ok()?))
                .is_some_and(|&word| word & !1 == address),
            RootKind::Handler { hart, line } => range(RootKind::VectorEntry { hart, line })
                .is_some_and(|within| view.makes(address, Some(within))),
            RootKind::SecondaryEntry { .. } => view.makes(address, None),
            RootKind::SecondaryFault { hart } => range(RootKind::SecondaryEntry { hart })
                .is_some_and(|within| view.makes(address, Some(within))),
        };
        if installed {
            checked.push(Checked {
                symbol: root.symbol.clone(),
                kind: root.kind,
                address,
            });
        } else {
            failures.push(format!(
                "`{}` ({:?}) at {address:#010x} is not installed where its kind says",
                root.symbol, root.kind
            ));
        }
    }
    let mut found = Vec::new();
    for bound in bounds {
        match view.symbols.get(bound) {
            Some(&address) => found.push((bound.clone(), address)),
            None => failures.push(format!("the layout's bound `{bound}` is not in the image")),
        }
    }
    if !failures.is_empty() {
        return Err(format!(
            "the declared roots refuse the image: {}",
            failures.join("; ")
        )
        .into());
    }
    Ok(Checks {
        roots: checked,
        bounds: found,
    })
}

#[cfg(test)]
mod tests;
