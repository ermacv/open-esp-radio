//! The types and globals the image's DWARF states, for one question: where a
//! static holds an object of a type by its name ([`crate::wakers`]).
use crate::dwarf::{Entry, Reader, Unit, reference, text};
use oer_analysis_elf::dwarf::gimli;
use oer_analysis_riscv_model::{Result, Work};
use oer_portable_values_address_space::{Address, Image, Offset};
use std::collections::BTreeMap;

/// One type's name and layout.
#[derive(Debug)]
struct Type {
    tag: gimli::DwTag,
    name: Option<String>,
    size: Option<u64>,
    /// Members (variants' members included) by offset, and their types.
    members: Vec<(u64, usize)>,
    /// The type a typedef, qualifier or pointer refers to.
    target: Option<usize>,
}

/// What the image's DWARF states about types and storage.
#[derive(Debug, Default)]
pub struct TypeFacts {
    types: BTreeMap<usize, Type>,
    /// Pieces of global variables: address, bytes (`None` for the whole
    /// variable), offset in the variable, the variable's type.
    globals: Vec<(Address<Image>, Option<u64>, u64, usize)>,
}

/// One unit's walk state of [`TypeWalk`].
#[derive(Default)]
struct UnitTypes {
    /// The type, subprogram or subroutine type each depth belongs to.
    owners: Vec<(isize, usize, gimli::DwTag)>,
}

/// Types collected by the common DWARF walk.
#[derive(Default)]
pub(crate) struct TypeWalk {
    facts: TypeFacts,
    unit: UnitTypes,
}

impl TypeWalk {
    pub(crate) fn begin_unit(&mut self) {
        self.unit = UnitTypes::default();
    }

    /// What one entry states.
    pub(crate) fn entry<'d>(
        &mut self,
        dwarf: &gimli::Dwarf<Reader<'d>>,
        unit: &Unit<'d>,
        entry: &Entry<'d>,
        depth: isize,
        offset: usize,
        control: &mut Work,
    ) -> Result<()> {
        let facts = &mut self.facts;
        let state = &mut self.unit;
        state.owners.retain(|(at, ..)| *at < depth);
        let name = entry
            .attr_value(gimli::DW_AT_name)
            .and_then(|value| text(dwarf, unit, value));
        let size = entry
            .attr_value(gimli::DW_AT_byte_size)
            .and_then(|value| value.udata_value());
        let type_of = entry
            .attr_value(gimli::DW_AT_type)
            .and_then(|value| reference(unit, value));
        let tag = entry.tag();
        match tag {
            gimli::DW_TAG_structure_type
            | gimli::DW_TAG_union_type
            | gimli::DW_TAG_enumeration_type
            | gimli::DW_TAG_base_type
            | gimli::DW_TAG_array_type
            | gimli::DW_TAG_pointer_type
            | gimli::DW_TAG_subroutine_type
            | gimli::DW_TAG_typedef
            | gimli::DW_TAG_const_type
            | gimli::DW_TAG_volatile_type
            | gimli::DW_TAG_restrict_type
            | gimli::DW_TAG_atomic_type
            | gimli::DW_TAG_reference_type
            | gimli::DW_TAG_rvalue_reference_type
            | gimli::DW_TAG_class_type => {
                facts.types.insert(
                    offset,
                    Type {
                        tag,
                        name,
                        size,
                        members: Vec::new(),
                        target: type_of,
                    },
                );
                state.owners.push((depth, offset, tag));
            }
            gimli::DW_TAG_member => {
                let location = match entry.attr_value(gimli::DW_AT_data_member_location) {
                    Some(value) => value.udata_value(),
                    None => Some(0),
                };
                // The innermost aggregate owning this member: a variant's
                // members belong to its enum.
                if let (Some(&(_, owner_id, _)), Some(location), Some(member)) = (
                    state.owners.iter().rev().find(|(_, _, tag)| {
                        matches!(
                            *tag,
                            gimli::DW_TAG_structure_type | gimli::DW_TAG_union_type
                        )
                    }),
                    location,
                    type_of,
                ) && let Some(owner) = facts.types.get_mut(&owner_id)
                {
                    owner.members.push((location, member));
                }
            }
            gimli::DW_TAG_variable => {
                let inside_function = state
                    .owners
                    .iter()
                    .any(|(_, _, tag)| *tag == gimli::DW_TAG_subprogram);
                if let (Some(gimli::AttributeValue::Exprloc(expression)), Some(ty)) =
                    (entry.attr_value(gimli::DW_AT_location), type_of)
                {
                    // A function's static is one too; its locals are not.
                    facts.add_global(&expression, unit.encoding(), ty, inside_function, control)?;
                }
            }
            gimli::DW_TAG_subprogram => {
                state.owners.push((depth, offset, tag));
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> TypeFacts {
        self.facts
    }
}

impl TypeFacts {
    /// The address of every object of the type `name` that a static holds,
    /// whole or as a member or array element at any depth (never behind a
    /// pointer), whether its section has contents or not.
    pub(crate) fn static_objects(
        &self,
        name: &str,
        control: &mut Work,
    ) -> Result<Vec<Address<Image>>> {
        fn visit(
            facts: &TypeFacts,
            id: usize,
            at: u64,
            name: &str,
            depth: usize,
            out: &mut Vec<u64>,
            control: &mut Work,
        ) -> Result<()> {
            control.checkpoint(1)?;
            if depth > 32 {
                return Ok(());
            }
            let Some((_, ty)) = facts.resolve(id) else {
                return Ok(());
            };
            if ty.name.as_deref() == Some(name) {
                out.push(at);
                return Ok(());
            }
            if ty.tag == gimli::DW_TAG_array_type {
                if let Some(element) = ty.target
                    && let Some(stride) = facts.size(element).filter(|size| *size != 0)
                    && let Some(size) = ty.size
                {
                    for index in 0..size / stride {
                        visit(
                            facts,
                            element,
                            at + index * stride,
                            name,
                            depth + 1,
                            out,
                            control,
                        )?;
                    }
                }
                return Ok(());
            }
            if ty.tag == gimli::DW_TAG_pointer_type || ty.tag == gimli::DW_TAG_reference_type {
                return Ok(());
            }
            for &(offset, member) in &ty.members {
                visit(facts, member, at + offset, name, depth + 1, out, control)?;
            }
            Ok(())
        }
        let mut addresses = Vec::new();
        for &(start, bytes, offset, ty) in &self.globals {
            control.checkpoint(1)?;
            let mut offsets = Vec::new();
            visit(self, ty, 0, name, 0, &mut offsets, control)?;
            for at in offsets {
                // A piece of a variable holds the bytes from its offset on.
                let Some(within) = at.checked_sub(offset) else {
                    continue;
                };
                if bytes.is_some_and(|bytes| within >= bytes) {
                    continue;
                }
                // The bytes into the variable, from its type's layout.
                if let Some(address) = Offset::of_field("variable offset", within)
                    .ok()
                    .and_then(|within| start.checked_add(within))
                {
                    addresses.push(address);
                }
            }
        }
        addresses.sort_unstable();
        addresses.dedup();
        Ok(addresses)
    }

    /// Record a global variable's location: an address, perhaps plus an
    /// offset into a block LLVM merged globals into, perhaps in pieces.
    fn add_global(
        &mut self,
        expression: &gimli::Expression<Reader<'_>>,
        encoding: gimli::Encoding,
        ty: usize,
        inside_function: bool,
        control: &mut Work,
    ) -> Result<()> {
        let mut operations = (*expression).operations(encoding);
        let mut pending: Option<Address<Image>> = None;
        let mut at = 0u64;
        let mut pieces = Vec::new();
        let mut static_location = true;
        while let Some(operation) = crate::dwarf::next_operation(&mut operations, control)? {
            static_location &= matches!(
                operation,
                gimli::Operation::Address { .. }
                    | gimli::Operation::PlusConstant { .. }
                    | gimli::Operation::Piece { .. }
            );
            match operation {
                gimli::Operation::Address { address } => {
                    pending = Address::of_field("DW_OP_addr", address).ok();
                }
                gimli::Operation::PlusConstant { value } => {
                    pending = pending.and_then(|address| {
                        address.checked_add(Offset::of_field("DW_OP_plus_uconst", value).ok()?)
                    });
                }
                gimli::Operation::Piece { size_in_bits, .. } => {
                    let bytes = size_in_bits / 8;
                    if let Some(address) = pending.take() {
                        pieces.push((address, Some(bytes), at));
                    }
                    at += bytes;
                }
                _ => {}
            }
        }
        if let Some(address) = pending {
            pieces.push((address, None, 0));
        }
        if inside_function && !static_location {
            return Ok(());
        }
        for (address, bytes, at) in pieces {
            self.globals.push((address, bytes, at, ty));
        }
        Ok(())
    }

    /// The type behind typedefs and qualifiers.
    fn resolve(&self, mut offset: usize) -> Option<(usize, &Type)> {
        for _ in 0..16 {
            let ty = self.types.get(&offset)?;
            match (ty.tag, ty.target) {
                (
                    gimli::DW_TAG_typedef
                    | gimli::DW_TAG_const_type
                    | gimli::DW_TAG_volatile_type
                    | gimli::DW_TAG_restrict_type
                    | gimli::DW_TAG_atomic_type,
                    Some(target),
                ) => {
                    offset = target;
                }
                _ => return Some((offset, ty)),
            }
        }
        None
    }

    fn size(&self, offset: usize) -> Option<u64> {
        let (_, ty) = self.resolve(offset)?;
        ty.size.or(match ty.tag {
            // A C pointer or reference may omit its size: an address's.
            gimli::DW_TAG_pointer_type
            | gimli::DW_TAG_reference_type
            | gimli::DW_TAG_rvalue_reference_type => Some(4),
            // An empty tuple or struct may omit its size.
            gimli::DW_TAG_structure_type if ty.members.is_empty() => Some(0),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_is_found_in_the_piece_that_holds_it() {
        let record = |name: &str, size, members| Type {
            tag: gimli::DW_TAG_structure_type,
            name: Some(name.into()),
            size: Some(size),
            members,
            target: None,
        };
        // A variable of 24 bytes with the object at 8, in two pieces: its
        // first 8 bytes at one address, the rest at another.
        let facts = TypeFacts {
            types: BTreeMap::from([
                (1, record("Table", 16, Vec::new())),
                (2, record("Holder", 24, vec![(8, 1)])),
            ]),
            globals: vec![
                (Address::new(0x2000), Some(8), 0, 2),
                (Address::new(0x3000), Some(16), 8, 2),
            ],
        };
        let found = facts
            .static_objects("Table", &mut Work::new(u64::MAX))
            .unwrap();
        assert_eq!(found, [Address::new(0x3000)]);
    }

    #[test]
    fn global_expression_rules_preserve_absolute_pieces_and_local_static_admission() {
        let collect = |bytes: &[u8], inside_function| {
            let expression = gimli::Expression(Reader::new(bytes, gimli::RunTimeEndian::Little));
            let encoding = gimli::Encoding {
                address_size: 4,
                format: gimli::Format::Dwarf32,
                version: 4,
            };
            let mut facts = TypeFacts::default();
            facts
                .add_global(
                    &expression,
                    encoding,
                    7,
                    inside_function,
                    &mut Work::new(u64::MAX),
                )
                .unwrap();
            facts
                .globals
                .into_iter()
                .map(|(address, bytes, at, ty)| (address.get(), bytes, at, ty))
                .collect::<Vec<_>>()
        };
        // Address plus constant, including function-local statics.
        let merged = [0x03, 0, 0x20, 0, 0, 0x23, 8];
        assert_eq!(collect(&merged, false), [(0x2008, None, 0, 7)]);
        assert_eq!(collect(&merged, true), [(0x2008, None, 0, 7)]);
        // Missing pieces advance offsets. A final unbounded address retains
        // the global decoder's original whole-variable offset of zero.
        let pieces = [0x93, 4, 0x03, 0, 0x21, 0, 0, 0x93, 4, 0x03, 0, 0x22, 0, 0];
        assert_eq!(
            collect(&pieces, false),
            [(0x2100, Some(4), 4, 7), (0x2200, None, 0, 7)]
        );
        // Global bit-piece rules intentionally differ from typed locals.
        assert_eq!(
            collect(&[0x03, 0, 0x20, 0, 0, 0x9d, 7, 1], false),
            [(0x2000, Some(0), 0, 7)]
        );
        // An unsupported operation is ignored at global scope but rejects
        // a function-local expression as evidence of a static object.
        let nop = [0x03, 0, 0x20, 0, 0, 0x96];
        assert_eq!(collect(&nop, false), [(0x2000, None, 0, 7)]);
        assert!(collect(&nop, true).is_empty());
    }
}
