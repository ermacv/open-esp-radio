//! Names and definitions of already resolved call targets. No diagnostic policy.
use super::*;
use crate::captured::visit_members;
use crate::in_process::Executable;
use oer_tools_analysis_blobray_domain::ElfKind;
use oer_tools_analysis_elf::{SymbolKind, classify as elf};

struct Definition {
    input: u64,
    symbol: SymbolId,
    name: Option<Vec<u8>>,
    offset: u64,
    section: Option<u32>,
    address: Option<u32>,
    function: bool,
    binding: u8,
}

/// One operation's symbol index, including the absolute symbols of an
/// executable input. Relocatable
/// section offsets never enter the image-address index.
pub(crate) struct Callees {
    definitions: Vec<Definition>,
    addresses: Vec<usize>,
    names: Vec<usize>,
}

impl Callees {
    pub fn capture(inputs: &[Executable], c: &mut Work) -> Result<Self> {
        let mut out = Self {
            definitions: Vec::new(),
            addresses: Vec::new(),
            names: Vec::new(),
        };
        for (input, executable) in inputs.iter().enumerate() {
            let mut position = RunPosition {
                input: Some(input as u64),
                ..RunPosition::default()
            };
            position.artifact(executable.id());
            c.set_position(position);
            visit_members(executable, c, &mut |member, c| {
                let Ok(bytes) = member.bytes else {
                    return Ok(());
                };
                let start = out.definitions.len();
                let mut symbols = Symbols {
                    input: input as u64,
                    catalog: &mut out,
                    executable: Vec::new(),
                };
                let (_, elf) = inspect_source(bytes, &member.id, c, &mut symbols)?;
                let Some(elf) = elf.filter(|elf| {
                    oer_tools_analysis_riscv_program::rv32::is_riscv32_little_endian(
                        elf.bits,
                        elf.little_endian,
                        elf.machine,
                    )
                }) else {
                    out.definitions.truncate(start);
                    return Ok(());
                };
                match elf.kind {
                    ElfKind::Object => {}
                    ElfKind::Executable => {
                        for definition in out.definitions.get_mut(start..).ok_or_else(invariant)? {
                            definition.address = u32::try_from(definition.offset).ok();
                        }
                    }
                    ElfKind::Other(_) => out.definitions.truncate(start),
                }
                Ok(())
            })?;
        }
        c.checkpoint(sort_work(out.definitions.len()))?;
        out.definitions
            .sort_unstable_by(|a, b| (&a.symbol, a.input).cmp(&(&b.symbol, b.input)));
        for (id, definition) in out.definitions.iter().enumerate() {
            c.checkpoint(1)?;
            if definition.address.is_some() {
                out.addresses.push(id);
            }
            if definition.binding != 0 && definition.name.is_some() {
                out.names.push(id);
            }
        }
        c.checkpoint(sort_work(out.addresses.len()) + sort_work(out.names.len()))?;
        out.addresses.sort_unstable_by_key(|&id| {
            out.definitions
                .get(id)
                .map(|d| (d.address, !d.function, d.binding != 1, d.input, id))
        });
        out.names.sort_unstable_by(|&a, &b| {
            out.definitions
                .get(a)
                .map(|d| &d.name)
                .cmp(&out.definitions.get(b).map(|d| &d.name))
        });
        Ok(out)
    }

    pub(crate) fn named_addresses(&self) -> impl Iterator<Item = (u32, &[u8])> {
        self.definitions
            .iter()
            .filter_map(|d| Some((d.address?, d.name.as_deref()?)))
    }
    pub(crate) fn len(&self) -> usize {
        self.definitions.len()
    }
    pub(crate) fn function_id(
        &self,
        function: &LibraryFunction,
        c: &mut Work,
    ) -> Result<Option<usize>> {
        c.checkpoint(lookup_work(self.definitions.len()))?;
        let start = self
            .definitions
            .partition_point(|d| d.symbol < function.symbol);
        for (offset, d) in self
            .definitions
            .get(start..)
            .ok_or_else(invariant)?
            .iter()
            .enumerate()
        {
            c.checkpoint(1)?;
            if d.symbol != function.symbol {
                break;
            }
            if d.input == function.input && d.function {
                return Ok(Some(start + offset));
            }
        }
        Ok(None)
    }
    pub(crate) fn definition(&self, id: usize) -> Option<(LibraryFunction, Option<CallKey>)> {
        let d = self.definitions.get(id).filter(|d| d.function)?;
        let f = LibraryFunction {
            input: d.input,
            symbol: d.symbol.clone(),
            name: d.name.clone(),
        };
        let key = d.address.map(CallKey::Address).or_else(|| {
            d.name
                .clone()
                .filter(|n| !n.is_empty())
                .map(CallKey::Symbol)
        });
        Some((f, key))
    }

    fn at_address(&self, address: u32, input: u64, c: &mut Work) -> Result<CallTarget> {
        c.checkpoint(lookup_work(self.addresses.len()))?;
        let start = self.addresses.partition_point(|&id| {
            self.definitions
                .get(id)
                .is_some_and(|d| d.address < Some(address))
        });
        let mut definition = None;
        let mut ambiguous = false;
        let mut same_name = true;
        for &id in self.addresses.get(start..).ok_or_else(invariant)? {
            c.checkpoint(1)?;
            let d = self.definitions.get(id).ok_or_else(invariant)?;
            if d.address != Some(address) {
                break;
            }
            match definition {
                None => definition = Some(d),
                Some(previous) if d.input == input && previous.input != input => {
                    definition = Some(d);
                    ambiguous = false;
                    same_name = true;
                }
                Some(previous)
                    if previous.input != input && previous.symbol.object != d.symbol.object =>
                {
                    ambiguous = true;
                    same_name &= previous.name == d.name;
                }
                _ => {}
            }
        }
        // Equal addresses in different images do not select an input.
        let mut target = definition.map_or(
            CallTarget {
                address: Some(address),
                function: None,
                name: None,
            },
            |d| self.target(d),
        );
        if ambiguous {
            target.function = None;
            if !same_name {
                target.name = None;
            }
        }
        Ok(target)
    }

    fn target(&self, definition: &Definition) -> CallTarget {
        CallTarget {
            address: definition.address,
            function: definition.function.then(|| LibraryFunction {
                input: definition.input,
                symbol: definition.symbol.clone(),
                name: definition.name.clone(),
            }),
            name: definition
                .name
                .as_deref()
                .filter(|name| !name.is_empty())
                .and_then(|name| std::str::from_utf8(name).ok())
                .map(str::to_owned),
        }
    }

    fn at_section(
        &self,
        object: &ObjectId,
        section: u32,
        offset: u64,
        input: u64,
        c: &mut Work,
    ) -> Result<Option<CallTarget>> {
        for definition in self.definitions.iter() {
            c.checkpoint(1)?;
            if definition.input == input
                && &definition.symbol.object == object
                && definition.section == Some(section)
                && definition.offset == offset
            {
                return Ok(Some(self.target(definition)));
            }
        }
        Ok(None)
    }

    fn reference(
        &self,
        reference: &ReferenceTarget,
        addend: i64,
        input: u64,
        c: &mut Work,
    ) -> Result<Option<CallTarget>> {
        if reference.definition == SymbolDefinition::Absolute {
            return reference
                .offset
                .checked_add_signed(addend)
                .and_then(|a| u32::try_from(a).ok())
                .map(|a| self.at_address(a, input, c))
                .transpose();
        }
        c.checkpoint(lookup_work(self.definitions.len()))?;
        let start = self
            .definitions
            .partition_point(|d| d.symbol < reference.symbol);
        if let Some(d) = self
            .definitions
            .get(start)
            .filter(|d| d.symbol == reference.symbol)
        {
            if addend != 0 {
                if let Some(address) = d.address {
                    return self
                        .at_address(address.wrapping_add(addend as u32) & !1, input, c)
                        .map(Some);
                }
                return match (d.section, d.offset.checked_add_signed(addend)) {
                    (Some(section), Some(offset)) => {
                        self.at_section(&d.symbol.object, section, offset, d.input, c)
                    }
                    _ => Ok(None),
                };
            }
            return Ok(Some(self.target(d)));
        }
        if reference.definition == SymbolDefinition::Section
            && let (Some(section), Some(offset)) = (
                reference.section,
                reference.offset.checked_add_signed(addend),
            )
        {
            if let Some(target) =
                self.at_section(&reference.symbol.object, section, offset, input, c)?
            {
                return Ok(Some(target));
            }
            return Ok(Some(CallTarget {
                address: None,
                function: None,
                name: (addend == 0)
                    .then(|| {
                        std::str::from_utf8(&reference.name)
                            .ok()
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned)
                    })
                    .flatten(),
            }));
        }
        if addend != 0 {
            return Ok(None);
        }
        c.checkpoint(lookup_work(self.names.len()))?;
        let start = self.names.partition_point(|&id| {
            self.definitions
                .get(id)
                .is_some_and(|d| d.name.as_deref() < Some(reference.name.as_slice()))
        });
        let mut unique = None;
        for &id in self.names.get(start..).ok_or_else(invariant)? {
            let d = self.definitions.get(id).ok_or_else(invariant)?;
            if d.name.as_deref() != Some(reference.name.as_slice()) {
                break;
            }
            c.checkpoint(1)?;
            if unique.is_some_and(|previous: &Definition| {
                previous.symbol.object != d.symbol.object || previous.offset != d.offset
            }) {
                unique = None;
                break;
            }
            unique = unique.or(Some(d));
        }
        Ok(Some(unique.map_or_else(
            || {
                CallTarget {
                    address: None,
                    function: None,
                    name: std::str::from_utf8(&reference.name)
                        .ok()
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned),
                }
            },
            |d| self.target(d),
        )))
    }
}

struct Symbols<'c> {
    input: u64,
    catalog: &'c mut Callees,
    executable: Vec<u32>,
}
impl ElfSink for Symbols<'_> {
    fn section(&mut self, r: &SectionRecord, _: &mut Work) -> Result<()> {
        if elf::SectionFlags(r.flags).executable() && r.size != 0 {
            self.executable.push(r.index);
        }
        Ok(())
    }
    fn symbol(&mut self, r: &SymbolRecord, c: &mut Work) -> Result<()> {
        c.checkpoint(1)?;
        let section = elf::symbol_section(r.raw_section, r.extended_section).index();
        let function = SymbolKind::of_type(r.symbol_type) == SymbolKind::Text
            && section.is_some_and(|s| self.executable.contains(&s));
        let absolute =
            elf::symbol_section(r.raw_section, r.extended_section) == elf::SymbolSection::Absolute;
        if !function && !absolute {
            return Ok(());
        }
        self.catalog.definitions.push(Definition {
            input: self.input,
            symbol: r.id.clone(),
            name: r.name.clone(),
            offset: r.value,
            section,
            address: absolute.then(|| u32::try_from(r.value).ok()).flatten(),
            function,
            binding: r.binding,
        });
        Ok(())
    }
    fn relocation(&mut self, _: &RelocationRecord, _: &mut Work) -> Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _: &Diagnostic, _: &mut Work) -> Result<()> {
        Ok(())
    }
}

fn sort_work(len: usize) -> u64 {
    (len as u64).saturating_mul(lookup_work(len))
}
fn lookup_work(len: usize) -> u64 {
    u64::from(len.max(1).ilog2() + 1)
}
/// INVARIANT: the catalog's ranges and ids index its own tables, built in
/// this module. Removed by ids the catalog issues as typed indices into
/// tables that never shrink.
fn invariant() -> Error {
    Error::new(ErrorCode::Invariant, "invalid read callee index")
}

/// Per-function relocation sites point at the transfer (the second instruction
/// of an AUIPC/JALR call pair), including tail-call pairs.
pub(crate) struct CallSites<'f, 'a> {
    facts: &'f Facts<'a>,
    relocations: Vec<(u64, &'a ReferenceTarget, i64)>,
    indirect: Vec<(u64, u8, i32)>,
    direct: Vec<(u64, u64)>,
    ready: bool,
}
impl<'f, 'a> CallSites<'f, 'a> {
    pub fn new(facts: &'f Facts<'a>) -> Self {
        Self {
            facts,
            relocations: Vec::new(),
            indirect: Vec::new(),
            direct: Vec::new(),
            ready: false,
        }
    }
    pub fn at(
        &mut self,
        site: u64,
        caller: &LibraryFunction,
        callees: &Callees,
        c: &mut Work,
    ) -> Result<Option<CallTarget>> {
        let input = caller.input;
        if let Some(transfer) = self.facts.transfer(site, c)? {
            return match transfer.target {
                AbstractValue::ImageAddress { address }
                | AbstractValue::Constant { value: address } => {
                    callees.at_address(*address, input, c).map(Some)
                }
                AbstractValue::Symbol { symbol, addend } => {
                    match self.facts.reference(symbol, c)? {
                        Some(reference) => callees.reference(reference, *addend, input, c),
                        None => Ok(None),
                    }
                }
                _ => Ok(None),
            };
        }
        if !self.ready {
            for record in self.facts.records() {
                c.checkpoint(1)?;
                if let FunctionRecord::Edge {
                    from,
                    target: Some(target),
                    relation: EdgeKind::Call | EdgeKind::Jump,
                    ..
                } = record
                {
                    self.direct.push((*from, *target));
                }
                if let FunctionRecord::Instruction {
                    offset,
                    decoded:
                        DecodedOp {
                            flow:
                                InstructionFlow::Indirect {
                                    base,
                                    offset: displacement,
                                    ..
                                },
                            ..
                        },
                    ..
                } = record
                {
                    self.indirect.push((*offset, *base, *displacement));
                }
                if let FunctionRecord::Reference {
                    raw,
                    reference_kind,
                    target,
                    addend: Some(addend),
                    known: true,
                    ..
                } = record
                {
                    let site = match reference_kind {
                        ReferenceKind::Call => raw.offset.checked_add(4),
                        ReferenceKind::Branch => Some(raw.offset),
                        _ => None,
                    };
                    if let Some(site) = site {
                        self.relocations.push((site, target, *addend));
                    }
                }
            }
            c.checkpoint(
                sort_work(self.relocations.len())
                    + sort_work(self.indirect.len())
                    + sort_work(self.direct.len()),
            )?;
            self.relocations.sort_unstable_by_key(|r| r.0);
            self.indirect.sort_unstable_by_key(|r| r.0);
            self.direct.sort_unstable_by_key(|r| r.0);
            self.ready = true;
        }
        c.checkpoint(lookup_work(self.relocations.len()))?;
        let start = self.relocations.partition_point(|r| r.0 < site);
        if let Some((_, reference, addend)) = self.relocations.get(start).filter(|r| r.0 == site) {
            return callees.reference(reference, *addend, input, c);
        }
        c.checkpoint(lookup_work(self.direct.len()) + lookup_work(callees.definitions.len()))?;
        let start = self.direct.partition_point(|r| r.0 < site);
        if let Some((_, target)) = self.direct.get(start).filter(|r| r.0 == site) {
            let current = callees
                .definitions
                .partition_point(|d| d.symbol < caller.symbol);
            if let Some(definition) = callees
                .definitions
                .get(current)
                .filter(|d| d.symbol == caller.symbol)
                && let Some(section) = definition.section
            {
                return callees.at_section(&caller.symbol.object, section, *target, input, c);
            }
        }
        c.checkpoint(lookup_work(self.indirect.len()))?;
        let start = self.indirect.partition_point(|r| r.0 < site);
        let Some((_, base, displacement)) = self.indirect.get(start).filter(|r| r.0 == site) else {
            return Ok(None);
        };
        let Some(state) = self.facts.call_inputs(site, c)? else {
            return Ok(None);
        };
        match state.registers.get(usize::from(*base)) {
            Some(
                AbstractValue::Constant { value: address }
                | AbstractValue::ImageAddress { address },
            ) => callees
                .at_address(address.wrapping_add(*displacement as u32) & !1, input, c)
                .map(Some),
            Some(AbstractValue::Symbol { symbol, addend }) => {
                let Some(addend) = addend.checked_add(i64::from(*displacement)) else {
                    return Ok(None);
                };
                match self.facts.reference(symbol, c)? {
                    Some(reference) => callees.reference(reference, addend, input, c),
                    None => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One RV32 member that defines the function `f`, with `e_type` as
    /// given.
    fn member(e_type: u16) -> Executable {
        let mut object = object::write::Object::new(
            object::BinaryFormat::Elf,
            object::Architecture::Riscv32,
            object::Endianness::Little,
        );
        let text = object.add_section(Vec::new(), b".text".to_vec(), object::SectionKind::Text);
        object.append_section_data(text, &[0x13, 0, 0, 0], 4);
        object.add_symbol(object::write::Symbol {
            name: b"f".to_vec(),
            value: 0,
            size: 4,
            kind: object::SymbolKind::Text,
            scope: object::SymbolScope::Linkage,
            weak: false,
            section: object::write::SymbolSection::Section(text),
            flags: object::SymbolFlags::None,
        });
        let mut bytes = object.write().expect("synthetic object");
        bytes
            .get_mut(16..18)
            .expect("ELF header")
            .copy_from_slice(&e_type.to_le_bytes());
        Executable::new(bytes)
    }

    #[test]
    fn only_an_object_or_an_executable_defines_callees() {
        let defined = |e_type: u16| {
            Callees::capture(&[member(e_type)], &mut Work::new(u64::MAX))
                .expect("captured")
                .definitions
                .iter()
                .filter_map(|d| d.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(defined(1), [b"f".to_vec()], "ET_REL");
        // ET_DYN: a shared library's symbols are streamed, but they are not
        // definitions of the called.
        assert_eq!(defined(3), Vec::<Vec<u8>>::new(), "ET_DYN");
    }

    #[test]
    fn equal_rom_addresses_keep_a_common_name_without_selecting_an_image() {
        {
            let mut callees =
                Callees::capture(&[], &mut Work::new(u64::MAX)).expect("empty catalog");
            for input in 0..2 {
                callees.definitions.push(Definition {
                    input,
                    symbol: SymbolId {
                        object: ObjectId {
                            artifact: ArtifactId::of_bytes(&[input as u8]),
                            location: ObjectLocation::Standalone,
                        },
                        table: SymbolTableKind::Static,
                        table_section: 1,
                        index: 1,
                    },
                    name: Some(b"printf".to_vec()),
                    offset: 0x4000,
                    section: Some(1),
                    address: Some(0x4000),
                    function: true,
                    binding: 1,
                });
                callees.addresses.push(input as usize);
            }
            let shared = callees
                .at_address(0x4000, 2, &mut Work::new(u64::MAX))
                .expect("cross-image target");
            assert_eq!(shared.address, Some(0x4000));
            assert_eq!(shared.name.as_deref(), Some("printf"));
            assert_eq!(shared.function, None);
            let local = callees
                .at_address(0x4000, 1, &mut Work::new(u64::MAX))
                .expect("same-image target");
            assert_eq!(local.function.expect("defining function").input, 1);
            callees
                .definitions
                .get_mut(1)
                .expect("second executable input")
                .name = Some(b"memcpy".to_vec());
            assert_eq!(
                callees
                    .at_address(0x4000, 2, &mut Work::new(u64::MAX))
                    .expect("ambiguous target")
                    .name,
                None
            );
            assert_eq!(
                callees
                    .at_address(0x5000, 2, &mut Work::new(u64::MAX))
                    .expect("unnamed target"),
                CallTarget {
                    address: Some(0x5000),
                    function: None,
                    name: None
                }
            );
        }
    }
}
