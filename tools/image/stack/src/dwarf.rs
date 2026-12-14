//! Facts an image's DWARF states: the chain of functions inlined at an
//! address, what a function returns ([`Returned`]), where every
//! copy of a function lies, inlined or not, which copies a parameter of
//! the executor's task-poll mark type marks ([`Marked`]), and the types,
//! globals and signatures of [`TypeFacts`].
//!
//! [`read`] reads the return types, the copies and the type facts in one
//! pass over the debug sections borrowed from the ELF's bytes (a compressed
//! one is an error: `oer-tools-analysis-elf` reads none), and admits everything it
//! keeps or builds on the way in the analysis's working memory; what only
//! the pass needs borrows its strings from the sections. Inline chains are
//! addr2line's, over sections shared with the same bytes
//! ([`Symbolizer::shared`]): the caches it grows as it answers are the
//! library's own, which the working memory does not account.
use crate::cha::{TypeFacts, TypeWalk};
use oer_tools_analysis_elf::dwarf::{DebugSections, SliceReader, Symbolizer, gimli};
use oer_tools_analysis_riscv_decode::{Address, Image};
use oer_tools_analysis_riscv_model::{CallBehavior, Callee, Error, ErrorCode, Result, Work};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) mod locations;
use locations::{LocalLocations, LocationQueries, LocationWalk};

pub(crate) type Reader<'d> = SliceReader<'d>;
pub(crate) type Unit<'d> = gimli::Unit<Reader<'d>>;
pub(crate) type Entry<'d> = gimli::DebuggingInformationEntry<Reader<'d>>;

/// The debug information of one ELF.
pub struct Dwarf {
    /// What the function entered at each address returns, where the DWARF
    /// states it.
    returns: BTreeMap<Address<Image>, Return>,
    /// Every concrete subprogram entry at this address agrees on
    /// DW_AT_noreturn=true, directly or through its declaration/origin.
    /// Missing or conflicting facts answer false.
    noreturn: BTreeMap<Address<Image>, bool>,
    /// Each named subprogram's path, by its offset in `.debug_info`.
    paths: BTreeMap<usize, String>,
    /// Each copy's start and the offset of the subprogram it copies.
    copies: Vec<(Address<Image>, usize)>,
    /// The copies of the subprograms a [`crate::TASK_POLL_MARK`] parameter
    /// marks.
    marked: Marked,
}

/// Where the copies of the subprograms that take a parameter of one type
/// lie: the entry of each out-of-line copy, and the first address of each
/// inlined one. A subprogram is marked when one of its own formal
/// parameters names the type, or when the subprogram its origin or
/// specification names is.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Marked {
    pub out_of_line: BTreeSet<Address<Image>>,
    /// Each inlined copy's start, with its inline chain (innermost first,
    /// then the function it is inlined in), read once with the DWARF.
    pub inlined: BTreeMap<Address<Image>, Vec<String>>,
}

/// What the DWARF states a function returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Returned<'a> {
    /// A type, by its qualified name, such as `core::task::wake::RawWaker`;
    /// empty for an unnamed one, such as a pointer.
    Type(&'a str),
    /// Nothing: the subprogram, or the one it names by origin, lies in a
    /// unit that describes types and names no return type.
    Nothing,
    /// The DWARF does not say: no subprogram enters there, its unit
    /// describes no types (a library built with line tables only, such as
    /// the precompiled `core`), its origin chain is broken, or two
    /// descriptions of the entry disagree.
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Return {
    Type(String),
    Nothing,
    Unknown,
}

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::Integrity, message.into())
}

pub(crate) fn dwarf_error(error: gimli::Error) -> Error {
    invalid(format!("DWARF: {error}"))
}

/// Shared expression decoding and work/error accounting. Global addresses
/// and typed local pieces deliberately retain separate interpretation rules.
pub(crate) fn next_operation<'d>(
    operations: &mut gimli::OperationIter<Reader<'d>>,
    control: &mut Work,
) -> Result<Option<gimli::Operation<Reader<'d>>>> {
    let operation = operations.next().map_err(dwarf_error)?;
    if operation.is_some() {
        control.checkpoint(1)?;
    }
    Ok(operation)
}

/// A demangled name without the crate disambiguators v0 symbols carry
/// (`core[1a2b]::task` reads `core::task`).
pub(crate) fn plain(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut depth = 0_u32;
    for c in name.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// The bytes of the string an attribute names, borrowed from the sections.
pub(crate) fn bytes<'d>(
    dwarf: &gimli::Dwarf<Reader<'d>>,
    unit: &Unit<'d>,
    value: gimli::AttributeValue<Reader<'d>>,
) -> Option<&'d [u8]> {
    dwarf.attr_string(unit, value).ok().map(|name| name.slice())
}

/// The string an attribute names, lossily decoded.
pub(crate) fn text<'d>(
    dwarf: &gimli::Dwarf<Reader<'d>>,
    unit: &Unit<'d>,
    value: gimli::AttributeValue<Reader<'d>>,
) -> Option<String> {
    bytes(dwarf, unit, value).map(|name| String::from_utf8_lossy(name).into_owned())
}

/// The offset in `.debug_info` a reference attribute names.
pub(crate) fn reference(
    unit: &Unit<'_>,
    value: gimli::AttributeValue<Reader<'_>>,
) -> Option<usize> {
    match value {
        gimli::AttributeValue::UnitRef(offset) => offset
            .to_debug_info_offset(&unit.header)
            .map(|offset| offset.0),
        gimli::AttributeValue::DebugInfoRef(offset) => Some(offset.0),
        _ => None,
    }
}

/// Select a source DIE identity, preferring a present abstract_origin to a
/// specification. This does not inherit any attribute: each consumer keeps
/// its own rules for following this reference.
pub(crate) fn origin_reference(unit: &Unit<'_>, entry: &Entry<'_>) -> Option<usize> {
    entry
        .attr_value(gimli::DW_AT_abstract_origin)
        .or_else(|| entry.attr_value(gimli::DW_AT_specification))
        .and_then(|value| reference(unit, value))
}

/// Read the debug information of `elf`: its DWARF facts and type facts,
/// admitted in `keep`, which the caller holds while it keeps them. The
/// PC-specific local/parameter locations are not read here: they need the
/// instruction pass's [`LocationQueries`] ([`read_locations`]).
pub fn read(elf: &Arc<[u8]>, control: &mut Work) -> Result<(Dwarf, TypeFacts)> {
    let file = oer_tools_analysis_elf::Executable::read(elf).map_err(|_| invalid("invalid ELF"))?;
    let sections =
        DebugSections::load(file.contents()).map_err(|error| invalid(error.to_string()))?;
    let dwarf = sections
        .dwarf()
        .map_err(|error| invalid(error.to_string()))?;
    let mut returns = Returns::default();
    let mut copies = Copies::default();
    let mut types = TypeWalk::default();
    let mut units = dwarf.units();
    while let Some(header) = units.next().map_err(dwarf_error)? {
        let unit = dwarf.unit(header).map_err(dwarf_error)?;
        returns.begin_unit();
        types.begin_unit();
        let mut entries = unit.entries();
        while let Some(entry) = entries.next_dfs().map_err(dwarf_error)? {
            control.checkpoint(1)?;
            let Some(offset) = entry
                .offset()
                .to_debug_info_offset(&unit.header)
                .map(|offset| offset.0)
            else {
                continue;
            };
            let depth = entry.depth();
            returns.entry(&dwarf, &unit, entry, depth, offset)?;
            copies.entry(&dwarf, &unit, entry, offset)?;
            types.entry(&dwarf, &unit, entry, depth, offset, control)?;
        }
    }
    copies.resolve_origins(control)?;
    let mut marked = returns.marked(crate::TASK_POLL_MARK, control)?;
    // The inlined boundaries' chains, read now: the tables the image keeps
    // hold no reader of lines.
    let lines = Lines::of(elf)?;
    for (&start, chain) in &mut marked.inlined {
        *chain = lines.inline_chain(start)?;
    }
    let mut types = types.finish();
    types.source = Some(elf.clone());
    let mut out = Dwarf {
        returns: BTreeMap::new(),
        noreturn: BTreeMap::new(),
        paths: copies.paths,
        copies: copies.copies,
        marked,
    };
    returns.finish(&mut out, control)?;
    Ok((out, types))
}

/// Read the PC-specific local/parameter locations of the ELF `types` came
/// from into `types`, admitted in `keep`, keeping only the locations
/// `queries` can ask for ([`LocationQueries::keeps`]). `queries` come from
/// the instruction pass of the same ELF ([`crate::location_queries`]); the
/// typed consumers ask nothing outside them. A second read is refused: the
/// first one's admitted records stay in `keep`.
pub fn read_locations(
    types: &mut TypeFacts,
    queries: &LocationQueries,
    control: &mut Work,
) -> Result<()> {
    if types.locations.is_some() {
        return Err(Error::new(
            ErrorCode::Incompatible,
            "typed locations were already read",
        ));
    }
    let elf = types
        .source
        .clone()
        .ok_or_else(|| Error::new(ErrorCode::Incompatible, "type facts have no source ELF"))?;
    let file =
        oer_tools_analysis_elf::Executable::read(&elf).map_err(|_| invalid("invalid ELF"))?;
    let sections =
        DebugSections::load(file.contents()).map_err(|error| invalid(error.to_string()))?;
    let dwarf = sections
        .dwarf()
        .map_err(|error| invalid(error.to_string()))?;
    let mut locations = LocalLocations::default();
    let mut units = dwarf.units();
    while let Some(header) = units.next().map_err(dwarf_error)? {
        let unit = dwarf.unit(header).map_err(dwarf_error)?;
        let mut walk = LocationWalk::new(&mut locations, queries);
        let mut entries = unit.entries();
        while let Some(entry) = entries.next_dfs().map_err(dwarf_error)? {
            control.checkpoint(1)?;
            let Some(offset) = entry
                .offset()
                .to_debug_info_offset(&unit.header)
                .map(|offset| offset.0)
            else {
                continue;
            };
            walk.entry(&dwarf, &unit, entry, offset, control)?;
        }
    }
    types.locations = Some(locations);
    Ok(())
}

/// Where a subprogram entry's description continues.
#[derive(Clone, Copy)]
enum Link {
    None,
    To(usize),
    /// An origin attribute that names no entry.
    Invalid,
}

/// A subprogram entry, abstract or concrete: its return type's offset, its
/// origin and its unit.
struct Subprogram {
    returns: Option<usize>,
    noreturn: Option<bool>,
    origin: Link,
    unit: usize,
    /// Whether one of its own formal parameters has the mark type.
    marked: bool,
}

/// Every concrete subprogram's entry and what it returns, its own return
/// type or, through `DW_AT_abstract_origin` and `DW_AT_specification`, its
/// origin's.
#[derive(Default)]
struct Returns<'d> {
    /// The named namespaces and types the current entry lies in: depth and
    /// offset.
    scope: Vec<(isize, usize)>,
    /// Each named namespace and type: the scope it lies in and its name.
    nodes: BTreeMap<usize, (Option<usize>, &'d [u8])>,
    /// The named types among them.
    types: Vec<usize>,
    /// Every subprogram entry, by its offset in `.debug_info`.
    subprograms: BTreeMap<usize, Subprogram>,
    /// The innermost subprogram entry the current entry lies in: its depth
    /// and offset.
    enclosing: Vec<(isize, usize)>,
    /// Each formal parameter's subprogram and the offset of its type, for
    /// the mark resolved once every type's name is known.
    parameters: Vec<(usize, usize)>,
    /// Each inlined copy's first address and the subprogram it names.
    inlined: Vec<(Address<Image>, usize)>,
    /// Each concrete subprogram's entry address and offset.
    concrete: Vec<(Address<Image>, usize)>,
    /// Whether each unit read so far describes any type.
    typed_units: Vec<bool>,
}

impl<'d> Returns<'d> {
    fn begin_unit(&mut self) {
        self.scope.clear();
        self.enclosing.clear();
        self.typed_units.push(false);
    }

    #[allow(clippy::too_many_arguments)]
    fn entry(
        &mut self,
        dwarf: &gimli::Dwarf<Reader<'d>>,
        unit: &Unit<'d>,
        entry: &Entry<'d>,
        depth: isize,
        offset: usize,
    ) -> Result<()> {
        self.scope.retain(|(at, _)| *at < depth);
        self.enclosing.retain(|(at, _)| *at < depth);
        let tag = entry.tag();
        let unit_index = self.typed_units.len().saturating_sub(1);
        if matches!(
            tag,
            gimli::DW_TAG_base_type
                | gimli::DW_TAG_structure_type
                | gimli::DW_TAG_union_type
                | gimli::DW_TAG_enumeration_type
                | gimli::DW_TAG_pointer_type
                | gimli::DW_TAG_array_type
                | gimli::DW_TAG_subroutine_type
                | gimli::DW_TAG_typedef
        ) && let Some(typed) = self.typed_units.last_mut()
        {
            *typed = true;
        }
        let named = matches!(
            tag,
            gimli::DW_TAG_namespace
                | gimli::DW_TAG_structure_type
                | gimli::DW_TAG_union_type
                | gimli::DW_TAG_enumeration_type
                | gimli::DW_TAG_base_type
                | gimli::DW_TAG_typedef
        );
        if named {
            if let Some(name) = entry
                .attr_value(gimli::DW_AT_name)
                .and_then(|value| bytes(dwarf, unit, value))
            {
                let parent = self.scope.last().map(|&(_, parent)| parent);
                self.nodes.insert(offset, (parent, name));
                if tag != gimli::DW_TAG_namespace {
                    self.types.push(offset);
                }
                // Nested types live in the type's scope.
                self.scope.push((depth, offset));
            }
        } else if tag == gimli::DW_TAG_subprogram {
            let returns = entry
                .attr_value(gimli::DW_AT_type)
                .and_then(|returns| reference(unit, returns));
            // As `origin_reference`: a present abstract origin wins, and one
            // that names no entry does not fall through.
            let origin = match entry
                .attr_value(gimli::DW_AT_abstract_origin)
                .or_else(|| entry.attr_value(gimli::DW_AT_specification))
            {
                None => Link::None,
                Some(value) => reference(unit, value).map_or(Link::Invalid, Link::To),
            };
            let subprogram = Subprogram {
                returns,
                noreturn: entry
                    .attr_value(gimli::DW_AT_noreturn)
                    .map(|value| value == gimli::AttributeValue::Flag(true)),
                origin,
                unit: unit_index,
                marked: false,
            };
            self.subprograms.insert(offset, subprogram);
            self.enclosing.push((depth, offset));
            let Some(gimli::AttributeValue::Addr(low)) = entry.attr_value(gimli::DW_AT_low_pc)
            else {
                return Ok(());
            };
            let Ok(low) = Address::of_field("DW_AT_low_pc", low) else {
                return Ok(());
            };
            self.concrete.push((low, offset));
        } else if tag == gimli::DW_TAG_formal_parameter {
            // Only a subprogram's own parameter: one of an inlined copy
            // names its origin's and is no new fact.
            if let Some(&(at, subprogram)) = self.enclosing.last()
                && at == depth - 1
                && let Some(parameter) = entry
                    .attr_value(gimli::DW_AT_type)
                    .and_then(|value| reference(unit, value))
            {
                self.parameters.push((subprogram, parameter));
            }
        } else if tag == gimli::DW_TAG_inlined_subroutine
            && let Some(origin) = origin_reference(unit, entry)
        {
            let start = match entry.attr_value(gimli::DW_AT_low_pc) {
                Some(gimli::AttributeValue::Addr(low)) => Some(low),
                _ => {
                    let mut ranges = dwarf.die_ranges(unit, entry).map_err(dwarf_error)?;
                    ranges.next().map_err(dwarf_error)?.map(|range| range.begin)
                }
            };
            if let Some(start) = start
                && let Ok(start) = Address::of_field("inlined start", start)
            {
                self.inlined.push((start, origin));
            }
        }
        Ok(())
    }

    /// The copies of the subprograms a parameter of the type named `mark`
    /// marks, directly or along their origin chains.
    fn marked(&mut self, mark: &str, control: &mut Work) -> Result<Marked> {
        for &(subprogram, parameter) in &self.parameters {
            control.checkpoint(1)?;
            if self.types.binary_search(&parameter).is_ok()
                && self.qualified(parameter) == mark
                && let Some(entry) = self.subprograms.get_mut(&subprogram)
            {
                entry.marked = true;
            }
        }
        let mut marked = Marked::default();
        for &(low, offset) in &self.concrete {
            if self.chain_marked(offset, control)? && !marked.out_of_line.contains(&low) {
                marked.out_of_line.insert(low);
            }
        }
        for &(start, origin) in &self.inlined {
            if self.chain_marked(origin, control)? && !marked.inlined.contains_key(&start) {
                marked.inlined.insert(start, Vec::new());
            }
        }
        Ok(marked)
    }

    /// Whether the subprogram at `offset` or one along its origin chain is
    /// marked; a broken link or a cycle ends the chain unmarked.
    fn chain_marked(&self, offset: usize, control: &mut Work) -> Result<bool> {
        let mut at = offset;
        for _ in 0..=self.subprograms.len() {
            control.checkpoint(1)?;
            let Some(subprogram) = self.subprograms.get(&at) else {
                return Ok(false);
            };
            if subprogram.marked {
                return Ok(true);
            }
            match subprogram.origin {
                Link::To(next) => at = next,
                Link::None | Link::Invalid => return Ok(false),
            }
        }
        Ok(false)
    }

    /// The qualified name of the type at `offset`: its scope's names and
    /// its own, joined by `::`.
    fn qualified(&self, offset: usize) -> String {
        let mut parts = Vec::new();
        let mut at = Some(offset);
        while let Some(node) = at.and_then(|offset| self.nodes.get(&offset)) {
            parts.push(String::from_utf8_lossy(node.1));
            at = node.0;
        }
        parts.reverse();
        parts.join("::")
    }

    /// What the subprogram entry at `offset` returns: the first return type
    /// along its origin chain, or nothing where the chain ends in a typed
    /// unit without one.
    fn resolve(&self, offset: usize, control: &mut Work) -> Result<Return> {
        let mut at = offset;
        // Stop at a reference to no subprogram, a broken link or a cycle.
        for _ in 0..=self.subprograms.len() {
            control.checkpoint(1)?;
            let Some(subprogram) = self.subprograms.get(&at) else {
                return Ok(Return::Unknown);
            };
            if let Some(returns) = subprogram.returns {
                let name = if self.types.binary_search(&returns).is_ok() {
                    self.qualified(returns)
                } else {
                    String::new()
                };
                return Ok(Return::Type(name));
            }
            match subprogram.origin {
                Link::To(next) => at = next,
                Link::Invalid => return Ok(Return::Unknown),
                Link::None => {
                    return Ok(if self.typed_units.get(subprogram.unit) == Some(&true) {
                        Return::Nothing
                    } else {
                        Return::Unknown
                    });
                }
            }
        }
        Ok(Return::Unknown)
    }

    /// DWARF 5 sections 2.13.2 and 3.3.8 allow declaration/origin facts
    /// to be omitted on a concrete subprogram. A present attribute wins;
    /// false or malformed flags never fall through to an inherited true.
    fn resolve_noreturn(&self, offset: usize, control: &mut Work) -> Result<bool> {
        let mut at = offset;
        for _ in 0..=self.subprograms.len() {
            control.checkpoint(1)?;
            let Some(subprogram) = self.subprograms.get(&at) else {
                return Ok(false);
            };
            if let Some(proof) = subprogram.noreturn {
                return Ok(proof);
            }
            match subprogram.origin {
                Link::To(next) => at = next,
                Link::None | Link::Invalid => return Ok(false),
            }
        }
        Ok(false)
    }

    fn finish(self, out: &mut Dwarf, control: &mut Work) -> Result<()> {
        for &(low, offset) in &self.concrete {
            let proof = self.resolve_noreturn(offset, control)?;
            let proof = proof && out.noreturn.get(&low).copied().unwrap_or(true);
            out.noreturn.insert(low, proof);
            let returned = self.resolve(offset, control)?;
            // Descriptions of one entry that disagree say nothing.
            let returned = match out.returns.get(&low) {
                Some(earlier) if *earlier != returned => Return::Unknown,
                _ => returned,
            };
            out.returns.insert(low, returned);
        }
        Ok(())
    }
}

impl CallBehavior for Dwarf {
    fn noreturn(&self, callee: Callee<'_>) -> bool {
        matches!(callee, Callee::Address(address) if self.noreturn.get(&address) == Some(&true))
    }
}

/// Every subprogram's and inlined subroutine's copy and the paths of named
/// subprograms, for [`Dwarf::instances`].
#[derive(Default)]
struct Copies {
    paths: BTreeMap<usize, String>,
    copies: Vec<(Address<Image>, usize)>,
    /// Abstract subprograms can name their declaration through specification.
    origins: BTreeMap<usize, usize>,
}

impl Copies {
    #[allow(clippy::too_many_arguments)]
    fn entry<'d>(
        &mut self,
        dwarf: &gimli::Dwarf<Reader<'d>>,
        unit: &Unit<'d>,
        entry: &Entry<'d>,
        offset: usize,
    ) -> Result<()> {
        let tag = entry.tag();
        if tag != gimli::DW_TAG_subprogram && tag != gimli::DW_TAG_inlined_subroutine {
            return Ok(());
        }
        if let Some(value) = entry.attr_value(gimli::DW_AT_linkage_name)
            && let Some(linkage) = text(dwarf, unit, value)
        {
            let path = plain(&oer_tools_analysis_elf::demangle(&linkage));
            self.paths.insert(offset, path);
        }
        // A copy names its subprogram by origin, or is one itself.
        let origin = if let Some(origin) = origin_reference(unit, entry) {
            self.origins.insert(offset, origin);
            origin
        } else {
            offset
        };
        let start = match entry.attr_value(gimli::DW_AT_low_pc) {
            Some(gimli::AttributeValue::Addr(low)) => Some(low),
            _ => {
                let mut ranges = dwarf.die_ranges(unit, entry).map_err(dwarf_error)?;
                ranges.next().map_err(dwarf_error)?.map(|range| range.begin)
            }
        };
        if let Some(start) = start
            && start != 0
            && let Ok(start) = Address::of_field("copy start", start)
        {
            self.copies.push((start, origin));
        }
        Ok(())
    }

    fn resolve_origins(&mut self, control: &mut Work) -> Result<()> {
        for (_, origin) in &mut self.copies {
            // Stop at a named subprogram, a missing reference or a cycle.
            for _ in 0..=self.origins.len() {
                control.checkpoint(1)?;
                if self.paths.contains_key(origin) {
                    break;
                }
                let Some(next) = self.origins.get(origin) else {
                    break;
                };
                *origin = *next;
            }
        }
        Ok(())
    }
}

/// The source lines and inline chains of an image's code: a reader of its
/// own over the image's shared bytes, whose lazily read units are its
/// holder's alone. The image's [`Dwarf`] tables hold none, so that the
/// image is read from several threads; a check that asks for lines makes
/// its own.
pub struct Lines {
    symbolizer: Symbolizer,
}

impl Lines {
    /// The lines of the ELF `elf`.
    pub fn of(elf: &Arc<[u8]>) -> Result<Self> {
        Ok(Self {
            symbolizer: Symbolizer::shared(elf.clone())
                .map_err(|error| invalid(error.to_string()))?,
        })
    }

    /// The functions inlined at `address`, innermost first, then the
    /// function they are inlined in, by their demangled paths; empty where
    /// the DWARF covers no code.
    pub fn inline_chain(&self, address: Address<Image>) -> Result<Vec<String>> {
        Ok(self
            .symbolizer
            .frames(u64::from(address.get()))
            .map_err(|error| invalid(error.to_string()))?
            .into_iter()
            .filter_map(|frame| frame.function)
            .map(|name| plain(&name))
            .collect())
    }

    /// The source line of the code at `address`, `file:line` of its innermost
    /// frame; none where the DWARF covers no code there or names no line.
    pub fn source_line(&self, address: Address<Image>) -> Result<Option<String>> {
        let frames = self
            .symbolizer
            .frames(u64::from(address.get()))
            .map_err(|error| invalid(error.to_string()))?;
        Ok(frames
            .into_iter()
            .find_map(|frame| match (frame.file, frame.line) {
                (Some(file), Some(line)) => Some(format!("{file}:{line}")),
                _ => None,
            }))
    }
}

impl Dwarf {
    /// The copies of the executor's task poll boundaries: the subprograms
    /// a parameter of type [`crate::TASK_POLL_MARK`] marks.
    pub fn poll_boundaries(&self) -> &Marked {
        &self.marked
    }

    /// What the function entered at `function` returns.
    pub fn returned(&self, function: Address<Image>) -> Returned<'_> {
        match self.returns.get(&function) {
            Some(Return::Type(name)) => Returned::Type(name),
            Some(Return::Nothing) => Returned::Nothing,
            Some(Return::Unknown) | None => Returned::Unknown,
        }
    }

    /// Where every copy of each function named in `functions` (by its
    /// demangled path, as [`Dwarf::inline_chain`] names functions) lies: the
    /// entry of each out-of-line copy and the first address of each inlined
    /// one.
    pub fn instances(&self, functions: &[&str]) -> BTreeMap<String, Vec<Address<Image>>> {
        let mut found: BTreeMap<String, Vec<Address<Image>>> = functions
            .iter()
            .map(|function| ((*function).to_owned(), Vec::new()))
            .collect();
        for &(start, origin) in &self.copies {
            if let Some(name) = self.paths.get(&origin)
                && let Some(starts) = found.get_mut(name)
            {
                starts.push(start);
            }
        }
        for starts in found.values_mut() {
            starts.sort_unstable();
            starts.dedup();
        }
        found
    }
}

#[cfg(test)]
mod tests;
