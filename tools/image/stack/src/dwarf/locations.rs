//! Optional PC-specific variable/parameter locations, read by
//! [`crate::read_locations`] for the [`LocationQueries`] the instruction pass
//! built. Attribute inheritance and piece acceptance retain the typed
//! consumer's rules; machine-register aliases are prepared separately from
//! instructions.
use super::{Entry, Reader, Unit, dwarf_error, next_operation, origin_reference, reference};
use oer_portable_address_space::{Address, Displacement, Image, Offset};
use oer_tools_analysis_elf::dwarf::gimli;

/// Code from its first address to the one past its end.
type Range = (Address<Image>, Address<Image>);
use oer_tools_analysis_riscv_model::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Place {
    /// The value (or a piece of it) is in a register.
    Register(u8),
    /// Bytes of the value are stored at register + offset.
    Memory(u8, Displacement),
    /// A pointer's value is register + offset.
    Pointer(u8, Displacement),
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Location {
    pub(crate) start: Address<Image>,
    pub(crate) end: Address<Image>,
    pub(crate) owner: usize,
    pub(crate) offset: Offset,
    pub(crate) bytes: Option<Offset>,
    pub(crate) place: Place,
}

/// Where the typed-location consumer can ask, built from the instruction
/// pass before the locations are read ([`crate::location_queries`]). A
/// [`Location`] is kept only when [`Self::keeps`] it; every other one is
/// skipped by the consumer on its own conditions, so the answers are those
/// of the complete collection.
#[derive(Debug, Default)]
pub struct LocationQueries {
    /// PCs at which a register of any place may be asked (`fields`):
    /// sorted and unique once finished.
    points: Vec<Address<Image>>,
}

impl LocationQueries {
    pub(crate) fn point(&mut self, pc: Address<Image>) {
        self.points.push(pc);
    }

    /// Sort the points in place.
    pub(crate) fn finish(&mut self, control: &mut Work) -> Result<()> {
        let charge = |count: usize| {
            (count as u64).saturating_mul(u64::from(usize::BITS - count.leading_zeros()))
        };
        control.checkpoint(charge(self.points.len()))?;
        self.points.sort_unstable();
        self.points.dedup();
        Ok(())
    }

    /// Queries of exactly `points`, finished.
    #[cfg(test)]
    pub(crate) fn asking(points: &[Address<Image>]) -> Self {
        let mut queries = Self::default();
        for &pc in points {
            queries.point(pc);
        }
        queries.finish(&mut Work::new(u64::MAX)).unwrap();
        queries
    }

    /// `location` is kept when its range `[start, end)` contains a point:
    /// the consumer reads only locations containing its PC.
    pub(crate) fn keeps(&self, location: &Location) -> bool {
        let at = self.points.partition_point(|&pc| pc < location.start);
        self.points.get(at).is_some_and(|&pc| pc < location.end)
    }
}

#[derive(Debug, Default)]
pub(crate) struct LocalLocations {
    /// A concrete/abstract variable's own type and its origin.
    pub(crate) variables: BTreeMap<usize, (Option<usize>, Option<usize>)>,
    pub(crate) registers: BTreeMap<u8, Vec<Location>>,
}

impl LocalLocations {
    pub(crate) fn variable_type(&self, mut owner: usize) -> Option<usize> {
        for _ in 0..16 {
            let &(ty, origin) = self.variables.get(&owner)?;
            if ty.is_some() {
                return ty;
            }
            owner = origin?;
        }
        None
    }

    fn add(&mut self, location: Location, queries: &LocationQueries) {
        if !queries.keeps(&location) {
            return;
        }
        let register = match location.place {
            Place::Register(register)
            | Place::Memory(register, _)
            | Place::Pointer(register, _) => register,
            Place::Unknown => return,
        };
        let locations = self.registers.entry(register).or_default();
        locations.push(location);
    }

    /// Each supported expression is a sequence of independent, byte-aligned
    /// pieces. Empty/unsupported pieces still advance the object offset.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn expression(
        &mut self,
        expression: gimli::Expression<Reader<'_>>,
        encoding: gimli::Encoding,
        owner: usize,
        ranges: &[(Address<Image>, Address<Image>)],
        queries: &LocationQueries,
        control: &mut Work,
    ) -> Result<()> {
        let mut operations = expression.operations(encoding);
        let mut place = Place::Unknown;
        let mut offset = Offset::new(0);
        let mut started = false;
        let mut valid = true;
        while let Some(operation) = next_operation(&mut operations, control)? {
            match operation {
                gimli::Operation::Register { register } if !started => {
                    place = u8::try_from(register.0)
                        .ok()
                        .filter(|r| *r < 32)
                        .map(Place::Register)
                        .unwrap_or(Place::Unknown);
                    started = true;
                }
                gimli::Operation::RegisterOffset {
                    register, offset, ..
                } if !started => {
                    // An offset past 32 bits, as a register past the 32,
                    // is a place the analysis does not know.
                    place = u8::try_from(register.0)
                        .ok()
                        .filter(|r| *r < 32)
                        .zip(i32::try_from(offset).ok())
                        .map(|(r, offset)| Place::Memory(r, Displacement::new(offset)))
                        .unwrap_or(Place::Unknown);
                    started = true;
                }
                gimli::Operation::StackValue => {
                    place = match place {
                        Place::Memory(register, offset) => Place::Pointer(register, offset),
                        _ => Place::Unknown,
                    };
                }
                gimli::Operation::Piece {
                    size_in_bits,
                    bit_offset,
                } => {
                    if size_in_bits % 8 != 0 || bit_offset.is_some_and(|bit| bit != 0) {
                        // Unsupported bit pieces also make all subsequent
                        // byte offsets ambiguous.
                        return Ok(());
                    }
                    // A piece past the address space is unsupported as a
                    // bit piece is.
                    let Ok(bytes) = Offset::of_field("piece size", size_in_bits / 8) else {
                        return Ok(());
                    };
                    if valid && size_in_bits % 8 == 0 && bit_offset.is_none_or(|bit| bit == 0) {
                        for &(start, end) in ranges {
                            control.checkpoint(1)?;
                            self.add(
                                Location {
                                    start,
                                    end,
                                    owner,
                                    offset,
                                    bytes: Some(bytes),
                                    place,
                                },
                                queries,
                            );
                        }
                    }
                    // A piece past the address space ends the reading, as an
                    // unsupported piece does.
                    let Some(next) = offset.checked_add(bytes) else {
                        return Ok(());
                    };
                    offset = next;
                    place = Place::Unknown;
                    started = false;
                    valid = true;
                }
                gimli::Operation::Nop => {}
                _ => valid = false,
            }
        }
        if valid && started {
            for &(start, end) in ranges {
                control.checkpoint(1)?;
                self.add(
                    Location {
                        start,
                        end,
                        owner,
                        offset,
                        bytes: None,
                        place,
                    },
                    queries,
                );
            }
        }
        Ok(())
    }
}

/// Per-unit lexical state.
pub(super) struct LocationWalk<'f, 'q> {
    facts: &'f mut LocalLocations,
    queries: &'q LocationQueries,
    scopes: Vec<(isize, Vec<Range>)>,
}

impl<'f, 'q> LocationWalk<'f, 'q> {
    pub(super) fn new(facts: &'f mut LocalLocations, queries: &'q LocationQueries) -> Self {
        Self {
            facts,
            queries,
            scopes: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn entry<'d>(
        &mut self,
        dwarf: &gimli::Dwarf<Reader<'d>>,
        unit: &Unit<'d>,
        entry: &Entry<'d>,
        owner: usize,
        control: &mut Work,
    ) -> Result<()> {
        let depth = entry.depth();
        self.scopes.retain(|(at, _)| *at < depth);
        if matches!(
            entry.tag(),
            gimli::DW_TAG_subprogram
                | gimli::DW_TAG_inlined_subroutine
                | gimli::DW_TAG_lexical_block
        ) {
            let mut ranges = dwarf.die_ranges(unit, entry).map_err(dwarf_error)?;
            let mut own = Vec::new();
            while let Some(range) = ranges.next().map_err(dwarf_error)? {
                control.checkpoint(1)?;
                if let (Ok(start), Ok(end)) = (
                    Address::of_field("range begin", range.begin),
                    Address::of_field("range end", range.end),
                ) {
                    own.push((start, end));
                }
            }
            if !own.is_empty() {
                self.scopes.push((depth, own));
            }
        }
        if !matches!(
            entry.tag(),
            gimli::DW_TAG_variable | gimli::DW_TAG_formal_parameter
        ) {
            return Ok(());
        }
        let ty = entry
            .attr_value(gimli::DW_AT_type)
            .and_then(|value| reference(unit, value));
        let origin = origin_reference(unit, entry);
        if ty.is_some() || origin.is_some() {
            self.facts.variables.insert(owner, (ty, origin));
        }
        let Some(value) = entry.attr_value(gimli::DW_AT_location) else {
            return Ok(());
        };
        match value {
            gimli::AttributeValue::Exprloc(expression) => {
                if entry.attr_value(gimli::DW_AT_start_scope).is_none()
                    && let Some((_, ranges)) = self.scopes.last()
                {
                    self.facts.expression(
                        expression,
                        unit.encoding(),
                        owner,
                        ranges,
                        self.queries,
                        control,
                    )?;
                }
            }
            value => {
                if let Some(mut list) = dwarf.attr_locations(unit, value).map_err(dwarf_error)? {
                    while let Some(location) = list.next().map_err(dwarf_error)? {
                        control.checkpoint(1)?;
                        if let (Ok(start), Ok(end)) = (
                            Address::of_field("location begin", location.range.begin),
                            Address::of_field("location end", location.range.end),
                        ) {
                            self.facts.expression(
                                location.data,
                                unit.encoding(),
                                owner,
                                &[(start, end)],
                                self.queries,
                                control,
                            )?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
