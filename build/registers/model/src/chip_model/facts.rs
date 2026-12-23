//! Intrinsic field facts, checked against the included layouts and root regions.

use std::collections::{BTreeMap, BTreeSet};

use oer_build_registers_shape::{
    layouts::{LayoutKind, MemoryLayout, check_carries},
    mmio::{self, BlockType, Context, Field, FieldClass, bits, mask, parse_bits},
};

use super::{Error, PlacedUnit, RamRegion, refused};

pub(super) fn check(
    context: Context<'_>,
    types: &BTreeMap<String, BlockType>,
    units: &BTreeMap<String, PlacedUnit>,
    layouts: &[MemoryLayout],
    regions: &[RamRegion],
) -> Result<(), Error> {
    for block in types.values() {
        let context = Context {
            path: &block.path,
            ..context
        };
        // A unit's pointers point to its own layouts, and they and its interrupt
        // pairs cite its own sources, which it has checked.
        let unit = units.get(block.name());
        let layouts = unit.map_or(layouts, |placed| placed.unit.layouts());
        // The fixed address prefix each high field supplies, by field.
        let mut prefixes = BTreeMap::new();
        for (key, register) in &block.templates {
            for field in &register.fields {
                if let Some(pointer) = &field.pointer {
                    if unit.is_none() {
                        let entity = format!("{}.{key}.{}", block.name(), field.name);
                        context.sources(&entity, &pointer.sources)?;
                    }
                    check_pointer(context, block, key, field, layouts, regions, &mut prefixes)?;
                }
            }
        }
        if unit.is_none() {
            for pair in &block.file.interrupt_pairs {
                context.sources(&pair_entity(block, pair), &pair.sources)?;
            }
        }
        check_pairs(context, block)?;
        // A unit's own fields carry its own layouts: it has checked them.
        if !units.contains_key(block.name()) {
            check_carries(block, layouts)?;
        }
    }
    Ok(())
}

fn check_pointer<'b>(
    context: Context<'_>,
    block: &'b BlockType,
    key: &str,
    field: &'b Field,
    layouts: &[MemoryLayout],
    regions: &[RamRegion],
    prefixes: &mut BTreeMap<&'b str, u64>,
) -> Result<(), Error> {
    let Some(pointer) = &field.pointer else {
        return Ok(());
    };
    let entity = format!("{}.{key}.{}", block.name(), field.name);
    let fail = |reason: String| refused(context, &entity, mmio::ErrorKind::Pointer(reason));
    if !matches!(
        field.class,
        FieldClass::Plain | FieldClass::WriteOnly | FieldClass::ReadOnly
    ) || !field.values.is_empty()
        || field.write_range.is_some()
        || field.value_range.is_some()
        || field.write_values_only
    {
        return Err(fail(
            "requires a plain, write-only or read-only field without a value domain".into(),
        ));
    }
    let (_, width) = parse_bits(&field.bits).map_err(|kind| refused(context, &entity, kind))?;
    let encoding = &pointer.encoding;
    // The shift is a bit of the 32 (its reading refused any other).
    let shift = encoding.shift.to_u32();
    if encoding.width != width
        || bits(encoding.width)
            .checked_add(shift)
            .is_none_or(|bits| bits > 32)
        || (encoding.low_bits && (bits(width) == 32 || shift != 0))
        || (encoding.high_field.is_some() && !encoding.low_bits)
    {
        return Err(fail("encoding must fill the field, fit a 32-bit address, and use high-field only with unshifted low-bits".into()));
    }
    let region = regions
        .iter()
        .find(|region| region.name == pointer.placement)
        .ok_or_else(|| {
            fail(format!(
                "placement {} is no RAM region of the root",
                pointer.placement
            ))
        })?;
    let end = region.base + region.size - 1; // Root ranges were checked before facts.
    let covered = bits(width) + shift;
    if end > u64::from(u32::MAX) || (region.base >> covered) != (end >> covered) {
        return Err(fail(
            "placement crosses the encoding's fixed high-address prefix".into(),
        ));
    }
    if let Some(name) = &pointer.points_to {
        let layout = layouts
            .iter()
            .find(|layout| layout.name == *name)
            .ok_or_else(|| fail(format!("points-to layout {name} is not included")))?;
        if !matches!(layout.kind, LayoutKind::Words | LayoutKind::Array)
            || layout.placement != [pointer.placement.clone()]
        {
            return Err(fail(format!(
                "layout {name} must be a word or array layout placed in the pointer's region alone"
            )));
        }
        let alignment = 1u32 << shift;
        if pointer.member_offset >= layout.size
            || !pointer.member_offset.is_multiple_of(alignment)
            || !layout.align.is_multiple_of(alignment)
        {
            return Err(fail("member-offset must lie inside the target and target alignment must preserve the encoding's omitted low bits".into()));
        }
    } else if pointer.member_offset != 0 || shift != 0 {
        return Err(fail(
            "raw buffer pointers have no member-offset or omitted low bits".into(),
        ));
    }
    if let Some(reference) = &encoding.high_field {
        let high = reference
            .rsplit_once('.')
            .and_then(|(register, name)| {
                block
                    .templates
                    .get(register)?
                    .fields
                    .iter()
                    .find(|field| field.name == name)
            })
            .ok_or_else(|| fail(format!("high-field {reference} is no field of this type")))?;
        let (_, high_width) =
            parse_bits(&high.bits).map_err(|kind| refused(context, &entity, kind))?;
        if bits(high_width) != 32 - bits(width)
            || high.pointer.is_some()
            || (field.class.written() && high.class != FieldClass::Plain)
            || !high.class.readable()
        {
            return Err(fail("high-field must supply the remaining address bits and be readable (plain for a writable pointer)".into()));
        }
        // Its one value is the placement's prefix: no domain of its own.
        if !high.values.is_empty()
            || high.value_range.is_some()
            || high.write_range.is_some()
            || high.write_values_only
        {
            return Err(fail(format!(
                "high-field {reference} takes the placement's address prefix alone and has no value domain"
            )));
        }
        let prefix = region.base >> bits(width);
        if *prefixes.entry(reference.as_str()).or_insert(prefix) != prefix {
            return Err(fail(format!(
                "high-field {reference} supplies another pointer's different prefix"
            )));
        }
    }
    Ok(())
}

/// How an error names a pair of `block`.
fn pair_entity(block: &BlockType, pair: &mmio::InterruptPair) -> String {
    format!("{}.{} -> {}", block.name(), pair.status, pair.clear)
}

fn check_pairs(context: Context<'_>, block: &BlockType) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for pair in &block.file.interrupt_pairs {
        let entity = pair_entity(block, pair);
        let fail =
            |reason: String| refused(context, &entity, mmio::ErrorKind::InterruptPair(reason));
        if !seen.insert(&pair.status) {
            return Err(fail(
                "a status register has exactly one clear register".into(),
            ));
        }
        let status = block
            .templates
            .get(&pair.status)
            .ok_or_else(|| fail(format!("unknown status register {}", pair.status)))?;
        let clear = block
            .templates
            .get(&pair.clear)
            .ok_or_else(|| fail(format!("unknown clear register {}", pair.clear)))?;
        let bits = |fields: &[Field]| -> Result<u64, Error> {
            fields.iter().try_fold(0, |bits, field| {
                let (low, width) =
                    parse_bits(&field.bits).map_err(|kind| refused(context, &entity, kind))?;
                Ok(bits | mask(low, width))
            })
        };
        let shape = |register: &super::Register| {
            (
                register
                    .width
                    .unwrap_or_else(|| block.space().default_width()),
                register.dim.map(|dim| (dim.count, dim.stride)),
            )
        };
        if shape(status) != shape(clear)
            || status.fields.is_empty()
            || status.fifo.is_some()
            || status.data_port.is_some()
            || status.read_side_effect.is_some()
            || status
                .fields
                .iter()
                .any(|field| !field.class.readable() || field.class == FieldClass::ReadClears)
            || clear.fifo.is_some()
            || clear.data_port.is_some()
            || clear.read_side_effect.is_some()
            || clear.fields.iter().any(|field| {
                !matches!(
                    field.class,
                    FieldClass::WriteOneToClear | FieldClass::WriteTrigger
                )
            })
            || bits(&status.fields)? & !bits(&clear.fields)? != 0
        {
            return Err(fail("status must read without side effects, its lanes must be W1C/trigger lanes of the clear word, and both must repeat alike".into()));
        }
    }
    Ok(())
}
