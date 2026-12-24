//! The declared roots (`oer_build_chip_facts::roots::roots`) and the
//! layout's bounds (`oer_build_chip_facts::roots::layout_bounds`), checked against an image.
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

use oer_analysis_elf::Executable;
use oer_build_chip_facts::roots::{Presence, Root, RootKind};

use crate::Result;
use oer_portable_values_address_space::{Address, Image, Offset};

/// A trap entry an image installs in place of the chip's, for a window it
/// opens and closes itself (`[package.metadata.open-radio] installed-trap`):
/// the entry, the function that installs it, and the object whose every
/// word is the entry's address, where the image has one (a CLIC vector
/// table of its own).
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledTrap {
    pub entry: String,
    pub installer: String,
    #[serde(default)]
    pub holder: Option<String>,
}

/// An installed trap the image holds as declared.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedTrap {
    pub entry: Address<Image>,
    /// The holder's extent, where the declaration names one.
    pub holder: Option<(Address<Image>, Address<Image>)>,
}

/// What the check reads of an image.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct View {
    /// Every name of every function, with the function's start and end.
    pub functions: BTreeMap<String, (Address<Image>, Address<Image>)>,
    /// Every defined symbol's address, for the layout's bounds.
    pub symbols: BTreeMap<String, Address<Image>>,
    /// The ELF's entry point.
    pub entry: Address<Image>,
    /// The address each relocation of a code section makes, with the
    /// address it patches: `(at, target)`.
    pub references: Vec<(Address<Image>, Address<Image>)>,
    /// The vector table's words, hart after hart, where the image has one.
    pub vector_words: Vec<u32>,
    /// Every relocation of an allocated section, code or data, but one that
    /// names a linker script's absolute symbol: `(at, target)`.
    pub uses: Vec<(Address<Image>, Address<Image>)>,
    /// The data objects an installed trap names as holders: their start
    /// and their words.
    pub objects: BTreeMap<String, (Address<Image>, Vec<u32>)>,
}

impl View {
    /// The view of `elf`, whose vector table is `vector_table` with `words`
    /// words, where the stage has one.
    pub fn of(
        elf: &Executable<'_>,
        vector_table: Option<(&str, u32)>,
        holders: &[&str],
    ) -> Result<Self> {
        let mut functions = BTreeMap::new();
        for function in oer_analysis_riscv_program::code::functions(elf)? {
            // Its end, the address past its last byte; the top of the
            // space where its size would pass it.
            let end = function
                .address
                .checked_add(function.size)
                .unwrap_or(Address::new(u32::MAX));
            for name in function.names {
                functions.insert(name, (function.address, end));
            }
        }
        let mut symbols = BTreeMap::new();
        for symbol in elf.symbols() {
            if symbol.defined {
                symbols
                    .entry(symbol.name.to_owned())
                    .or_insert(Address::of_field("symbol address", symbol.address)?);
            }
        }
        let mut references = Vec::new();
        let code: Vec<oer_analysis_elf::SectionIndex> = elf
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
                if let (Ok(at), Ok(target)) = (
                    Address::of_field("relocation offset", relocation.at),
                    Address::of_field("relocation target", target),
                ) {
                    references.push((at, target));
                }
            }
        }
        let mut uses = Vec::new();
        let allocated: Vec<oer_analysis_elf::SectionIndex> = elf
            .sections()
            .filter(|section| section.allocated)
            .map(|section| section.index)
            .collect();
        for index in allocated {
            for relocation in elf.relocations(index)? {
                // A linker script's absolute symbol (a section's bound) names
                // no function or object, even where its value equals one's
                // address, as the census reads it.
                if let oer_analysis_elf::Target::Symbol(symbol) = relocation.target
                    && elf
                        .symbol_at(symbol)
                        .is_ok_and(|symbol| oer_build_image_stack::classes::names_a_bound(&symbol))
                {
                    continue;
                }
                let Ok(target) = elf.target_address(&relocation) else {
                    continue;
                };
                if let (Ok(at), Ok(target)) = (
                    Address::of_field("relocation offset", relocation.at),
                    Address::of_field("relocation target", target),
                ) {
                    uses.push((at, target));
                }
            }
        }
        let mut objects = BTreeMap::new();
        for &name in holders {
            let Some(symbol) = elf.symbol(name) else {
                continue;
            };
            let start = Address::of_field("symbol address", symbol.address)?;
            let section = elf
                .sections()
                .find(|section| section.contains(symbol.address))
                .ok_or_else(|| format!("the object `{name}` lies in no section"))?;
            let mut words = Vec::new();
            for word in 0..symbol.size / 4 {
                let address = symbol.address + 4 * word;
                words.push(section.word(address).ok_or_else(|| {
                    format!("the object `{name}` has no word at {address:#010x}")
                })?);
            }
            objects.insert(name.to_owned(), (start, words));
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
            entry: Address::of_field("ELF entry", elf.entry())?,
            references,
            vector_words,
            uses,
            objects,
        })
    }

    /// Whether a relocation inside `[start, end)` makes `target`; any code
    /// relocation where `within` is `None`.
    fn makes(
        &self,
        target: Address<Image>,
        within: Option<(Address<Image>, Address<Image>)>,
    ) -> bool {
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
    pub address: Address<Image>,
}

/// The roots and bounds an image was checked to hold.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Checks {
    pub roots: Vec<Checked>,
    /// The layout's bounds and their addresses.
    pub bounds: Vec<(String, Address<Image>)>,
}

impl Checks {
    /// The address of the root of `kind`, where the image has it.
    pub fn address(&self, kind: RootKind) -> Option<Address<Image>> {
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
    let word = |hart: u32, line: u32| {
        hart.checked_mul(slots)
            .and_then(|slot| slot.checked_add(line))
            .and_then(|slot| view.vector_words.get(usize::try_from(slot).ok()?))
            // The table's word, its low bit cleared, is the entry.
            .map(|&word| Address::new(word & !1))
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
                // A line's entry and the handler of its row are linked together or not at
                // all: a row whose line has no entry is entered by nobody.
                (Presence::Linked, RootKind::VectorEntry { hart, line }) => {
                    if range(RootKind::Handler { hart, line }).is_some() {
                        failures.push(format!("`{}` is missing beside its handler", root.symbol));
                    }
                }
                (Presence::Linked, RootKind::Handler { hart, line }) => {
                    if range(RootKind::VectorEntry { hart, line }).is_some() {
                        failures.push(format!(
                            "`{}` is missing beside its line's entry",
                            root.symbol
                        ));
                    }
                }
                (Presence::Linked, _) => {}
            }
            continue;
        };
        let installed = match root.kind {
            RootKind::StageEntry => view.entry == address,
            RootKind::ExceptionEntry => {
                range(RootKind::StageEntry).is_some_and(|within| view.makes(address, Some(within)))
            }
            RootKind::VectorEntry { hart, line } => word(hart, line) == Some(address),
            // The word of every line without an entry of its own, line 0 of each hart
            // among them.
            RootKind::UnservedEntry => roots.iter().all(|other| match other.kind {
                RootKind::VectorEntry { hart, line } => {
                    word(hart, 0) == Some(address)
                        && (view.functions.contains_key(&other.symbol)
                            || word(hart, line) == Some(address))
                }
                _ => true,
            }),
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

/// Check each installed trap of `traps` against `view`: its entry and its
/// installer are functions of the image; its holder, where it names one,
/// is an object of the image whose every word is the entry's address;
/// every use of the entry's address lies in the installer or in the
/// holder; every use of the holder's address lies in the installer. A
/// refusal names every trap that fails and why.
pub fn check_installed(view: &View, traps: &[InstalledTrap]) -> Result<Vec<CheckedTrap>> {
    let mut failures = Vec::new();
    let mut checked = Vec::new();
    for trap in traps {
        let function = |name: &str| view.functions.get(name).copied();
        let (Some((entry, _)), Some(installer)) =
            (function(&trap.entry), function(&trap.installer))
        else {
            failures.push(format!(
                "`{}` or its installer `{}` is not a function of the image",
                trap.entry, trap.installer
            ));
            continue;
        };
        let inside = |at: Address<Image>, (start, end): (Address<Image>, Address<Image>)| {
            start <= at && at < end
        };
        let holder = match &trap.holder {
            None => None,
            Some(name) => match view.objects.get(name) {
                Some((_, words)) if words.is_empty() => {
                    failures.push(format!(
                        "`{name}` has no size: a holder is an object with its extent"
                    ));
                    continue;
                }
                // Each word is the entry's address, as the object holds it.
                Some((start, words)) if words.iter().all(|&word| word == entry.get()) => {
                    let bytes = u64::try_from(words.len())?.saturating_mul(4);
                    let end = Offset::of_field("object size", bytes)
                        .ok()
                        .and_then(|bytes| start.checked_add(bytes))
                        .unwrap_or(Address::new(u32::MAX));
                    Some((*start, end))
                }
                Some(_) => {
                    failures.push(format!(
                        "`{name}` holds a word that is not `{}`'s address",
                        trap.entry
                    ));
                    continue;
                }
                None => {
                    failures.push(format!("`{name}` is not an object of the image"));
                    continue;
                }
            },
        };
        for &(at, target) in &view.uses {
            let place = if target == entry {
                Some(&trap.entry)
            } else if holder.is_some_and(|(start, _)| target == start) {
                trap.holder.as_ref()
            } else {
                None
            };
            let Some(name) = place else { continue };
            let allowed = inside(at, installer)
                || (target == entry && holder.is_some_and(|extent| inside(at, extent)));
            if !allowed {
                failures.push(format!(
                    "`{name}`'s address is made at {at:#010x}, outside `{}`{}",
                    trap.installer,
                    if target == entry && holder.is_some() {
                        " and its holder"
                    } else {
                        ""
                    }
                ));
            }
        }
        checked.push(CheckedTrap { entry, holder });
    }
    if !failures.is_empty() {
        return Err(format!(
            "the installed traps refuse the image: {}",
            failures.join("; ")
        )
        .into());
    }
    Ok(checked)
}

#[cfg(test)]
mod tests;
