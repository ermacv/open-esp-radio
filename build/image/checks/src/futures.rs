//! The runtime's futures and the large values their polls copy
//! ([`oer_build_image_report::futures`]).
//!
//! The image's DWARF names every future: a structure `{async_fn_env#N}`,
//! `{async_block_env#N}` or `{async_closure_env#N}` under its function's
//! namespace, its size, and a variant part whose variants are its states,
//! `SuspendK` for each wait, each a structure of the members held across that
//! wait, what the future captured among them. A member whose type is another
//! future's structure, or holds one in itself, says which future holds it, and
//! what is left of the member without the futures nested in it is its holder's
//! own ([`held`] refuses a future that holds too much of its own). The poll of a
//! future is the subprogram whose first parameter is that future's
//! `Pin<&mut _>`; each subprogram names the type it returns.
//!
//! Of two members of one wait with one name the compiler's debug information
//! gives the first twice, its type and its place with it (seen with rustc
//! 1.97.1), so the second is counted as the first is.
//!
//! [`walk`] reads the entries in one pass, as plain records; [`Facts::of`]
//! builds the futures, the polls and the returns from them; [`values`]
//! puts each copy site of at least [`VALUE_BYTES`] in the poll of its inline
//! chain's innermost poll and reads what it copies.

use std::collections::BTreeMap;

use oer_analysis_elf::dwarf::{DebugSections, SliceReader, gimli};
use oer_build_image_report::copies::Copies;
use oer_build_image_report::futures::{
    Future, Futures, Kind, MEMBER_BYTES, Member, Reading, VALUE_BYTES, Value, Wait,
};

use crate::Result;

/// The check of `futures`: no future holds more than `limit` octets of its own
/// across a wait. A whole future grows with every scope that nests; its own
/// octets name the function that keeps too much.
///
/// # Errors
///
/// Each such future, the most first, with the wait where it holds that much and
/// the members listed there.
pub fn held(futures: &Futures, limit: u32) -> Result<()> {
    let mut above: Vec<(&Future, &Wait)> = futures
        .futures
        .iter()
        .filter_map(|future| {
            let most = future.waits.iter().max_by_key(|wait| wait.own)?;
            (most.own > u64::from(limit)).then_some((future, most))
        })
        .collect();
    if above.is_empty() {
        return Ok(());
    }
    above.sort_by(|(a, most_a), (b, most_b)| {
        most_b
            .own
            .cmp(&most_a.own)
            .then_with(|| a.name.cmp(&b.name))
    });
    let named: Vec<String> = above
        .into_iter()
        .map(|(future, wait)| {
            format!(
                "  {} bytes in {} at {}\n    {}",
                wait.own,
                future.name,
                wait.source.as_deref().unwrap_or("?"),
                wait.members
                    .iter()
                    .map(|member| format!("{} {} ({})", member.name, member.bytes, member.ty))
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        })
        .collect();
    Err(format!(
        "futures that hold above {limit} bytes of their own across a wait \
         (`max_future_own_bytes`): lend what stays elsewhere, and end a value before the wait \
         that does not need it:\n{}",
        named.join("\n")
    )
    .into())
}

/// What an entry is, of what [`Facts::of`] reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tag {
    Namespace,
    /// A structure, union or enumeration: a type with a size and members.
    Composite,
    Member,
    VariantPart,
    Variant,
    Subprogram,
    Parameter,
    /// A type whose size is its own (base, ...) or its target's (a
    /// typedef, a qualifier).
    Type,
    /// A pointer or a reference: its size is its own, never its target's.
    Pointer,
    Array,
    Subrange,
    Other,
}

/// One debugging entry, as [`walk`] reads it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Entry {
    /// Its offset in the debug information: what a type reference names.
    pub offset: usize,
    pub depth: isize,
    pub tag: Option<Tag>,
    pub name: Option<String>,
    /// The linkage name, demangled without hashes and disambiguators.
    pub linkage: Option<String>,
    pub bytes: Option<u64>,
    /// The type it names, by offset.
    pub ty: Option<usize>,
    /// An array subrange's count.
    pub count: Option<u64>,
    /// `file:line` of its declaration.
    pub source: Option<String>,
}

/// What a type is: its qualified name, its size where it states one, the
/// type it stands for (a typedef, a qualifier, an array's element; never a
/// pointer's target).
#[derive(Clone, Debug, Default)]
struct TypeEntry {
    name: String,
    bytes: Option<u64>,
    ty: Option<usize>,
    array: Option<u64>,
}

/// The futures, the polls and the returns of an image.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    /// Every future, by its structure's qualified name.
    futures: BTreeMap<String, Future>,
    /// The future whose poll each function is, by its plain name.
    polls: BTreeMap<String, String>,
    /// The type each function returns, by its plain name: its name and
    /// its size.
    returns: BTreeMap<String, (String, u64)>,
}

/// A demangled name without the crate disambiguators v0 symbols carry
/// (`core[1a2b]::task` reads `core::task`).
pub(crate) fn plain(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut depth = 0_u32;
    for c in name.chars() {
        match c {
            '[' => depth = depth.saturating_add(1),
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// The kind of future a structure's name says it is.
fn future_kind(name: &str) -> Option<Kind> {
    if name.starts_with("{async_fn_env#") {
        Some(Kind::AsyncFn)
    } else if name.starts_with("{async_block_env#") {
        Some(Kind::AsyncBlock)
    } else if name.starts_with("{async_closure_env#") {
        Some(Kind::AsyncClosure)
    } else {
        None
    }
}

/// The futures nested in a value of some type, by value and never through a
/// pointer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Nested {
    /// Their octets together: of the variants of an enumeration the most.
    bytes: u64,
    /// The octets of the largest.
    largest: u64,
    /// Their structures, by offset.
    futures: Vec<usize>,
}

impl Nested {
    fn beside(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.or(Self { bytes: 0, ..other });
    }

    /// Where only one of the two exists at a time.
    fn or(&mut self, other: Self) {
        self.bytes = self.bytes.max(other.bytes);
        self.largest = self.largest.max(other.largest);
        self.futures.extend(other.futures);
    }
}

/// How deep one value is looked into: types nest a few dozen deep at most, and
/// no value holds its own type.
const NESTING: u32 = 64;

/// The entries as a tree of types.
struct Tree<'e> {
    entries: &'e [Entry],
    children: &'e [Vec<usize>],
    by_offset: &'e BTreeMap<usize, usize>,
}

impl Tree<'_> {
    fn children(&self, index: usize) -> impl Iterator<Item = (usize, &Entry)> {
        self.children
            .get(index)
            .into_iter()
            .flatten()
            .filter_map(|&child| self.entries.get(child).map(|entry| (child, entry)))
    }

    /// The futures nested in the members of the entry `index`: all its plain
    /// members, and of each variant part the variant that holds the most.
    fn in_members(&self, index: usize, deeper: u32) -> Nested {
        let mut nested = Nested::default();
        for (child, entry) in self.children(index) {
            match entry.tag {
                Some(Tag::Member) => {
                    if let Some(ty) = entry.ty {
                        nested.beside(self.nested(ty, deeper));
                    }
                }
                Some(Tag::VariantPart) => {
                    let mut most = Nested::default();
                    for (variant, _) in self
                        .children(child)
                        .filter(|(_, child)| child.tag == Some(Tag::Variant))
                    {
                        most.or(self.in_members(variant, deeper));
                    }
                    nested.beside(most);
                }
                _ => {}
            }
        }
        nested
    }

    /// The futures nested in a value of the type at `offset`.
    fn nested(&self, offset: usize, deeper: u32) -> Nested {
        let Some(deeper) = deeper.checked_sub(1) else {
            return Nested::default();
        };
        let Some((index, entry)) = self
            .by_offset
            .get(&offset)
            .and_then(|&index| self.entries.get(index).map(|entry| (index, entry)))
        else {
            return Nested::default();
        };
        match entry.tag {
            Some(Tag::Composite) if entry.name.as_deref().and_then(future_kind).is_some() => {
                let bytes = entry.bytes.unwrap_or_default();
                Nested {
                    bytes,
                    largest: bytes,
                    futures: vec![offset],
                }
            }
            Some(Tag::Composite) => self.in_members(index, deeper),
            Some(Tag::Type) => entry
                .ty
                .map(|ty| self.nested(ty, deeper))
                .unwrap_or_default(),
            Some(Tag::Array) => {
                let count = self
                    .children(index)
                    .filter(|(_, child)| child.tag == Some(Tag::Subrange))
                    .filter_map(|(_, child)| child.count)
                    .fold(1_u64, u64::saturating_mul);
                let one = entry
                    .ty
                    .map(|ty| self.nested(ty, deeper))
                    .unwrap_or_default();
                Nested {
                    bytes: one.bytes.saturating_mul(count),
                    ..one
                }
            }
            _ => Nested::default(),
        }
    }
}

impl Facts {
    /// The facts `entries` (one walk's, in its order) state.
    pub(crate) fn of(entries: &[Entry]) -> Self {
        // Each entry's parent, by index, and each entry's children.
        let mut parents: Vec<Option<usize>> = Vec::with_capacity(entries.len());
        let mut open: Vec<usize> = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            while open
                .last()
                .and_then(|&top| entries.get(top))
                .is_some_and(|top| top.depth >= entry.depth)
            {
                open.pop();
            }
            parents.push(open.last().copied());
            open.push(index);
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); entries.len()];
        for (index, parent) in parents.iter().enumerate() {
            if let Some(list) = parent.and_then(|parent| children.get_mut(parent)) {
                list.push(index);
            }
        }
        // The qualified name of each named entry: its namespaces' and
        // types' names above it.
        let qualified = |index: usize| -> String {
            let mut parts = Vec::new();
            let mut at = Some(index);
            while let Some(here) = at {
                if let Some(entry) = entries.get(here)
                    && matches!(entry.tag, Some(Tag::Namespace | Tag::Composite))
                    && let Some(name) = &entry.name
                {
                    parts.push(name.as_str());
                }
                at = parents.get(here).copied().flatten();
            }
            parts.reverse();
            parts.join("::")
        };
        let by_offset: BTreeMap<usize, usize> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.offset, index))
            .collect();
        let mut types: BTreeMap<usize, TypeEntry> = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate() {
            match entry.tag {
                Some(Tag::Pointer) => {
                    types.insert(
                        entry.offset,
                        TypeEntry {
                            name: entry.name.clone().unwrap_or_default(),
                            bytes: entry.bytes,
                            ty: None,
                            array: None,
                        },
                    );
                }
                Some(Tag::Composite | Tag::Type) => {
                    types.insert(
                        entry.offset,
                        TypeEntry {
                            name: match entry.tag {
                                Some(Tag::Composite) => qualified(index),
                                _ => entry.name.clone().unwrap_or_default(),
                            },
                            bytes: entry.bytes,
                            ty: entry.ty,
                            array: None,
                        },
                    );
                }
                Some(Tag::Array) => {
                    let count = children
                        .get(index)
                        .into_iter()
                        .flatten()
                        .filter_map(|&child| entries.get(child))
                        .filter(|child| child.tag == Some(Tag::Subrange))
                        .filter_map(|child| child.count)
                        .try_fold(1_u64, u64::checked_mul);
                    types.insert(
                        entry.offset,
                        TypeEntry {
                            name: entry.name.clone().unwrap_or_default(),
                            bytes: entry.bytes,
                            ty: entry.ty,
                            array: count,
                        },
                    );
                }
                _ => {}
            }
        }
        let size = |offset: usize| -> Option<u64> {
            let mut at = offset;
            // A chain of typedefs and qualifiers is short; a cycle is no
            // type.
            for _ in 0..16 {
                let found = types.get(&at)?;
                if let Some(bytes) = found.bytes {
                    return Some(bytes);
                }
                let element = found.ty?;
                if let Some(count) = found.array {
                    let mut element_at = element;
                    for _ in 0..16 {
                        let inner = types.get(&element_at)?;
                        if let Some(bytes) = inner.bytes {
                            return bytes.checked_mul(count);
                        }
                        element_at = inner.ty?;
                    }
                    return None;
                }
                at = element;
            }
            None
        };
        let type_name = |offset: usize| -> String {
            types
                .get(&offset)
                .map(|found| found.name.clone())
                .unwrap_or_default()
        };
        let child_entries = |index: usize| {
            children
                .get(index)
                .into_iter()
                .flatten()
                .filter_map(|&child| entries.get(child).map(|entry| (child, entry)))
        };
        let tree = Tree {
            entries,
            children: &children,
            by_offset: &by_offset,
        };
        let mut facts = Self::default();
        // The structure of each future a wait of another holds, with that other's.
        let mut held: Vec<(usize, String)> = Vec::new();
        // Each future's structure, by offset, and its qualified name.
        let mut structures: BTreeMap<usize, String> = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate() {
            let Some(kind) = entry
                .name
                .as_deref()
                .filter(|_| entry.tag == Some(Tag::Composite))
                .and_then(future_kind)
            else {
                continue;
            };
            let structure = qualified(index);
            structures.insert(entry.offset, structure.clone());
            if facts.futures.contains_key(&structure) {
                continue;
            }
            let mut waits = Vec::new();
            let mut child = 0_u64;
            for (part, _) in
                child_entries(index).filter(|(_, child)| child.tag == Some(Tag::VariantPart))
            {
                for (variant, _) in
                    child_entries(part).filter(|(_, child)| child.tag == Some(Tag::Variant))
                {
                    for (_, state) in
                        child_entries(variant).filter(|(_, child)| child.tag == Some(Tag::Member))
                    {
                        let Some(state_type) = state.ty.and_then(|ty| by_offset.get(&ty)) else {
                            continue;
                        };
                        let Some(number) = entries
                            .get(*state_type)
                            .and_then(|state| state.name.as_deref())
                            .and_then(|name| name.strip_prefix("Suspend"))
                            .and_then(|number| number.parse::<u32>().ok())
                        else {
                            continue;
                        };
                        let mut own = 0_u64;
                        for (ty, bytes) in child_entries(*state_type)
                            .filter(|(_, member)| member.tag == Some(Tag::Member))
                            .filter_map(|(_, member)| Some((member.ty?, size(member.ty?)?)))
                        {
                            let nested = tree.nested(ty, NESTING);
                            own = own.saturating_add(bytes.saturating_sub(nested.bytes));
                            child = child.max(nested.largest);
                            held.extend(
                                nested
                                    .futures
                                    .into_iter()
                                    .map(|future| (future, structure.clone())),
                            );
                        }
                        let mut members: Vec<Member> = child_entries(*state_type)
                            .filter(|(_, member)| member.tag == Some(Tag::Member))
                            .filter_map(|(_, member)| {
                                let ty = member.ty?;
                                Some(Member {
                                    name: member.name.clone().unwrap_or_default(),
                                    ty: type_name(ty),
                                    bytes: size(ty)?,
                                })
                            })
                            .filter(|member| member.bytes >= MEMBER_BYTES)
                            .collect();
                        members.sort_by(|a, b| {
                            b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name))
                        });
                        waits.push(Wait {
                            number,
                            source: state.source.clone(),
                            own,
                            members,
                        });
                    }
                }
            }
            waits.sort_by_key(|wait| wait.number);
            // The function or block it is the state of: the path above
            // the structure, with the structure's generic arguments.
            let above = parents
                .get(index)
                .copied()
                .flatten()
                .map(&qualified)
                .unwrap_or_default();
            let generics = entry
                .name
                .as_deref()
                .and_then(|name| name.find('<').map(|at| name.get(at..).unwrap_or_default()))
                .unwrap_or_default();
            let name = format!("{above}{generics}");
            facts.futures.insert(
                structure,
                Future {
                    name,
                    kind,
                    bytes: entry.bytes.unwrap_or_default(),
                    holder: None,
                    child,
                    waits,
                },
            );
        }
        // A future held in another's state: its first holder by the walk.
        let mut holders: BTreeMap<String, String> = BTreeMap::new();
        for (future, holder) in held {
            if let Some(future) = structures.get(&future).filter(|future| **future != holder) {
                holders.entry(future.clone()).or_insert(holder);
            }
        }
        for (held, holder) in holders {
            let holder_name = facts.futures.get(&holder).map(|future| future.name.clone());
            if let (Some(future), Some(holder_name)) = (facts.futures.get_mut(&held), holder_name) {
                future.holder = Some(holder_name);
            }
        }
        // Each subprogram: the future it polls, the type it returns.
        for (index, entry) in entries.iter().enumerate() {
            if entry.tag != Some(Tag::Subprogram) {
                continue;
            }
            let Some(linkage) = &entry.linkage else {
                continue;
            };
            if let Some(ty) = entry.ty
                && let Some(bytes) = size(ty)
            {
                facts
                    .returns
                    .entry(linkage.clone())
                    .or_insert_with(|| (type_name(ty), bytes));
            }
            let first = child_entries(index)
                .find(|(_, child)| child.tag == Some(Tag::Parameter))
                .and_then(|(_, parameter)| parameter.ty)
                .map(&type_name);
            if let Some(first) = first
                && let Some(structure) = first
                    .strip_prefix("core::pin::Pin<&mut ")
                    .and_then(|inner| inner.strip_suffix('>'))
                && let Some(future) = facts.futures.get(structure)
            {
                facts
                    .polls
                    .entry(linkage.clone())
                    .or_insert_with(|| future.name.clone());
            }
        }
        facts
    }
}

/// An inline chain: each frame's function, plain, and its `file:line`,
/// innermost first.
pub(crate) type Frames = Vec<(Option<String>, Option<String>)>;

/// The inline chain at an address.
pub(crate) trait Chain {
    fn chain(&self, address: u32) -> Frames;
}

impl Chain for oer_analysis_elf::dwarf::Symbolizer {
    fn chain(&self, address: u32) -> Frames {
        self.frames(oer_portable_values_address_space::Address::new(address))
            .map(|frames| {
                frames
                    .into_iter()
                    .map(|frame| {
                        (
                            frame.function.as_deref().map(plain),
                            match (frame.file, frame.line) {
                                (Some(file), Some(line)) => Some(format!("{file}:{line}")),
                                _ => None,
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Each copy of `copies` of at least [`VALUE_BYTES`] whose inline chain
/// passes a future's poll, read by `facts`; `root` is cut from its sources.
pub(crate) fn values(facts: &Facts, copies: &Copies, chain: &impl Chain, root: &str) -> Vec<Value> {
    let mut values = Vec::new();
    for site in &copies.sites {
        let Some(bytes) = site
            .bytes
            .map(u64::from)
            .filter(|bytes| *bytes >= VALUE_BYTES)
        else {
            continue;
        };
        let frames = chain.chain(site.site);
        let Some((poll_at, poll)) = frames.iter().enumerate().find_map(|(at, (function, _))| {
            function
                .as_ref()
                .and_then(|function| facts.polls.get(function))
                .map(|poll| (at, poll.clone()))
        }) else {
            continue;
        };
        // The innermost function, where it is not the poll itself: the
        // value it returns.
        let returned = frames
            .first()
            .filter(|_| poll_at > 0)
            .and_then(|(function, _)| function.as_ref())
            .and_then(|function| {
                facts
                    .returns
                    .get(function)
                    .filter(|(_, size)| *size == bytes)
                    .map(|(ty, _)| (function.clone(), ty.clone()))
            });
        let reading = match returned {
            Some((function, ty)) => Reading::Returned { function, ty },
            None => {
                let futures: Vec<String> = facts
                    .futures
                    .values()
                    .filter(|future| future.bytes == bytes)
                    .map(|future| future.name.clone())
                    .collect();
                if futures.is_empty() {
                    Reading::Unnamed
                } else {
                    Reading::Future { futures }
                }
            }
        };
        values.push(Value {
            site: site.site,
            bytes,
            poll,
            frame: site.caller.name.clone(),
            source: frames
                .iter()
                .filter_map(|(_, line)| line.as_deref())
                .map(|line| line.strip_prefix(root).unwrap_or(line).to_owned())
                .collect(),
            reading,
        });
    }
    values.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.site.cmp(&b.site)));
    values
}

/// The record's part: `facts`' futures, largest first, and the values.
pub(crate) fn part(facts: Facts, values: Vec<Value>) -> Futures {
    let mut futures: Vec<Future> = facts.futures.into_values().collect();
    futures.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    Futures { futures, values }
}

/// The record's part of `image`'s futures, the copies of `copies` read
/// against them; `root` is the workspace's.
pub(crate) fn of(
    image: &crate::stack::Image,
    copies: &Copies,
    root: &std::path::Path,
) -> Result<Futures> {
    let root = format!("{}/", root.display());
    let facts = Facts::of(&walk(&image.elf, &root)?);
    let symbolizer = oer_analysis_elf::dwarf::Symbolizer::shared(image.elf.clone())?;
    let values = values(&facts, copies, &symbolizer, &root);
    Ok(part(facts, values))
}

/// A string attribute's value.
fn text<'d>(
    dwarf: &gimli::Dwarf<SliceReader<'d>>,
    unit: &gimli::Unit<SliceReader<'d>>,
    value: gimli::AttributeValue<SliceReader<'d>>,
) -> Option<String> {
    dwarf
        .attr_string(unit, value)
        .ok()
        .map(|text| text.to_string_lossy().into_owned())
}

/// An unsigned attribute's value; a file's index is a class of its own there.
fn number(value: gimli::AttributeValue<SliceReader<'_>>) -> Option<u64> {
    match value {
        gimli::AttributeValue::FileIndex(index) => Some(index),
        value => value.udata_value(),
    }
}

/// The size an entry of `tag` has: the `byte_size` it states; a pointer
/// that states none has its unit's address size (DWARF 5, 5.3: a pointer
/// type's size defaults to the target's address size).
fn stated_bytes(tag: Option<Tag>, byte_size: Option<u64>, address_size: u8) -> Option<u64> {
    match tag {
        Some(Tag::Pointer) => byte_size.or(Some(u64::from(address_size))),
        _ => byte_size,
    }
}

/// The debug-information offset a reference attribute names.
fn reference(
    unit: &gimli::Unit<SliceReader<'_>>,
    value: gimli::AttributeValue<SliceReader<'_>>,
) -> Option<usize> {
    match value {
        gimli::AttributeValue::UnitRef(offset) => offset
            .to_debug_info_offset(&unit.header)
            .map(|offset| offset.0),
        gimli::AttributeValue::DebugInfoRef(offset) => Some(offset.0),
        _ => None,
    }
}

/// The path of a unit's file `index`, `root` cut from it.
fn file<'d>(
    dwarf: &gimli::Dwarf<SliceReader<'d>>,
    unit: &gimli::Unit<SliceReader<'d>>,
    index: u64,
    root: &str,
) -> Option<String> {
    let program = unit.line_program.as_ref()?;
    let header = program.header();
    let entry = header.file(index)?;
    let name = text(dwarf, unit, entry.path_name())?;
    let path = if name.starts_with('/') {
        name
    } else {
        let directory = entry
            .directory(header)
            .and_then(|directory| text(dwarf, unit, directory))
            .unwrap_or_default();
        if directory.is_empty() {
            name
        } else {
            format!("{directory}/{name}")
        }
    };
    Some(
        path.strip_prefix(root)
            .map_or_else(|| path.clone(), str::to_owned),
    )
}

/// Every entry of `elf`'s DWARF [`Facts::of`] reads, in order; `root` (with
/// its trailing `/`) is cut from the sources.
pub(crate) fn walk(elf: &[u8], root: &str) -> Result<Vec<Entry>> {
    let executable = oer_analysis_elf::Executable::read(elf)?;
    let sections = DebugSections::load(executable.contents())?;
    let dwarf = sections.dwarf()?;
    let mut out = Vec::new();
    let mut units = dwarf.units();
    while let Some(header) = units.next()? {
        let unit = dwarf.unit(header)?;
        let mut entries = unit.entries();
        while let Some(entry) = entries.next_dfs()? {
            let Some(offset) = entry
                .offset()
                .to_debug_info_offset(&unit.header)
                .map(|offset| offset.0)
            else {
                continue;
            };
            let tag = match entry.tag() {
                gimli::DW_TAG_namespace => Some(Tag::Namespace),
                gimli::DW_TAG_structure_type
                | gimli::DW_TAG_union_type
                | gimli::DW_TAG_enumeration_type => Some(Tag::Composite),
                gimli::DW_TAG_member => Some(Tag::Member),
                gimli::DW_TAG_variant_part => Some(Tag::VariantPart),
                gimli::DW_TAG_variant => Some(Tag::Variant),
                gimli::DW_TAG_subprogram => Some(Tag::Subprogram),
                gimli::DW_TAG_formal_parameter => Some(Tag::Parameter),
                gimli::DW_TAG_pointer_type
                | gimli::DW_TAG_reference_type
                | gimli::DW_TAG_rvalue_reference_type => Some(Tag::Pointer),
                gimli::DW_TAG_base_type
                | gimli::DW_TAG_typedef
                | gimli::DW_TAG_const_type
                | gimli::DW_TAG_volatile_type
                | gimli::DW_TAG_subroutine_type => Some(Tag::Type),
                gimli::DW_TAG_array_type => Some(Tag::Array),
                gimli::DW_TAG_subrange_type => Some(Tag::Subrange),
                _ => Some(Tag::Other),
            };
            let attribute = |name| entry.attr_value(name);
            // Each kind of entry reads only what [`Facts::of`] asks of it;
            // any other entry keeps its place in the tree alone.
            let (named, typed, sized) = match tag {
                Some(Tag::Namespace) => (true, false, false),
                Some(Tag::Composite | Tag::Type | Tag::Pointer) => (true, true, true),
                Some(Tag::Member) => (true, true, false),
                Some(Tag::Array) => (false, true, true),
                Some(Tag::Subprogram | Tag::Parameter) => (false, true, false),
                _ => (false, false, false),
            };
            let source = if tag == Some(Tag::Member) {
                match (
                    attribute(gimli::DW_AT_decl_file)
                        .and_then(number)
                        .and_then(|index| file(&dwarf, &unit, index, root)),
                    attribute(gimli::DW_AT_decl_line).and_then(number),
                ) {
                    (Some(file), Some(line)) => Some(format!("{file}:{line}")),
                    _ => None,
                }
            } else {
                None
            };
            out.push(Entry {
                offset,
                depth: entry.depth(),
                tag,
                name: named
                    .then(|| {
                        attribute(gimli::DW_AT_name).and_then(|value| text(&dwarf, &unit, value))
                    })
                    .flatten(),
                linkage: (tag == Some(Tag::Subprogram))
                    .then(|| {
                        attribute(gimli::DW_AT_linkage_name)
                            .and_then(|value| text(&dwarf, &unit, value))
                            .map(|name| plain(&format!("{:#}", rustc_demangle::demangle(&name))))
                    })
                    .flatten(),
                bytes: sized
                    .then(|| {
                        stated_bytes(
                            tag,
                            attribute(gimli::DW_AT_byte_size).and_then(number),
                            unit.header.address_size(),
                        )
                    })
                    .flatten(),
                ty: typed
                    .then(|| attribute(gimli::DW_AT_type).and_then(|value| reference(&unit, value)))
                    .flatten(),
                count: (tag == Some(Tag::Subrange))
                    .then(|| attribute(gimli::DW_AT_count).and_then(number))
                    .flatten(),
                source,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
