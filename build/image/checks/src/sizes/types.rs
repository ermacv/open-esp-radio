//! Qualified DWARF names; generic arguments are retained verbatim from rustc.
//! DIE offsets are used only to follow references, never as comparison keys.
use crate::Result;
use oer_analysis_elf::{
    Executable,
    dwarf::{DebugSections, gimli},
};
use oer_build_image_report::memory::TYPE_MIN_BYTES;
use std::collections::{BTreeMap, BTreeSet};

type Reader<'a> = oer_analysis_elf::dwarf::SliceReader<'a>;
#[derive(Default)]
struct Type {
    name: Option<String>,
    size: Option<u64>,
    array: bool,
    composite: bool,
    target: Option<usize>,
    dimensions: Vec<Length>,
}

/// The length of one dimension of an array.
#[derive(Clone, Copy)]
enum Length {
    Of(u64),
    /// What a slice's pointer names, `[T]`: it has no size of its own.
    Slice,
}

pub(super) fn read(file: &Executable<'_>) -> Result<BTreeMap<String, u64>> {
    let sections = DebugSections::load(file.contents())?;
    let dwarf = sections.dwarf()?;
    let mut types = BTreeMap::<usize, Type>::new();
    let mut units = dwarf.units();
    while let Some(header) = units.next()? {
        let unit = dwarf.unit(header)?;
        let mut scopes = Vec::<(isize, String)>::new();
        let mut arrays = Vec::<(isize, usize)>::new();
        let mut entries = unit.entries();
        while let Some(entry) = entries.next_dfs()? {
            let depth = entry.depth();
            scopes.retain(|(d, _)| *d < depth);
            arrays.retain(|(d, _)| *d < depth);
            let Some(offset) = entry
                .offset()
                .to_debug_info_offset(&unit.header)
                .map(|o| o.0)
            else {
                return Err("sizes: unsupported type-unit DWARF".into());
            };
            let tag = entry.tag();
            if !matches!(
                tag,
                gimli::DW_TAG_namespace
                    | gimli::DW_TAG_subprogram
                    | gimli::DW_TAG_structure_type
                    | gimli::DW_TAG_union_type
                    | gimli::DW_TAG_enumeration_type
                    | gimli::DW_TAG_class_type
                    | gimli::DW_TAG_array_type
                    | gimli::DW_TAG_base_type
                    | gimli::DW_TAG_pointer_type
                    | gimli::DW_TAG_reference_type
                    | gimli::DW_TAG_rvalue_reference_type
                    | gimli::DW_TAG_typedef
                    | gimli::DW_TAG_const_type
                    | gimli::DW_TAG_volatile_type
                    | gimli::DW_TAG_subrange_type
            ) {
                continue;
            }
            let name = entry
                .attr_value(gimli::DW_AT_name)
                .map(|v| dwarf.attr_string(&unit, v))
                .transpose()?
                .map(|r| r.to_string().map(|s| s.to_owned()))
                .transpose()?;
            let composite = matches!(
                tag,
                gimli::DW_TAG_structure_type
                    | gimli::DW_TAG_union_type
                    | gimli::DW_TAG_enumeration_type
                    | gimli::DW_TAG_class_type
            );
            let array = tag == gimli::DW_TAG_array_type;
            let qualified = name.as_ref().map(|name| {
                scopes
                    .iter()
                    .map(|(_, n)| n.as_str())
                    .chain([name.as_str()])
                    .collect::<Vec<_>>()
                    .join("::")
            });
            let size = entry
                .attr_value(gimli::DW_AT_byte_size)
                .and_then(|v| v.udata_value())
                .or_else(|| {
                    matches!(
                        tag,
                        gimli::DW_TAG_pointer_type
                            | gimli::DW_TAG_reference_type
                            | gimli::DW_TAG_rvalue_reference_type
                    )
                    .then_some(u64::from(unit.header.address_size()))
                });
            let target = entry
                .attr_value(gimli::DW_AT_type)
                .and_then(|v| reference(&unit, v));
            if composite || array || size.is_some() || target.is_some() {
                types.insert(
                    offset,
                    Type {
                        name: qualified,
                        size,
                        array,
                        composite,
                        target,
                        dimensions: Vec::new(),
                    },
                );
            }
            if tag == gimli::DW_TAG_subrange_type
                && let Some(&(_, owner)) = arrays.last()
            {
                let count = entry.attr_value(gimli::DW_AT_count);
                let upper = entry.attr_value(gimli::DW_AT_upper_bound);
                let count = if count.is_none() && upper.is_none() {
                    Length::Slice
                } else {
                    count
                        .and_then(|v| v.udata_value())
                        .or_else(|| {
                            let lower = entry
                                .attr_value(gimli::DW_AT_lower_bound)
                                .and_then(|v| v.udata_value())
                                .unwrap_or(0);
                            upper?.udata_value()?.checked_sub(lower)?.checked_add(1)
                        })
                        .map(Length::Of)
                        .ok_or("sizes: array has no constant length")?
                };
                types
                    .get_mut(&owner)
                    .expect("array owner recorded")
                    .dimensions
                    .push(count);
            }
            if array {
                arrays.push((depth, offset));
            }
            if (composite || matches!(tag, gimli::DW_TAG_namespace | gimli::DW_TAG_subprogram))
                && let Some(name) = name
            {
                scopes.push((depth, name));
            }
        }
    }
    let mut out = BTreeMap::new();
    for (&offset, ty) in &types {
        if !ty.composite && !ty.array {
            continue;
        }
        if let Some((name, size)) = layout(offset, &types, &mut BTreeSet::new())?
            && size >= TYPE_MIN_BYTES
            && let Some(previous) = out.insert(name.clone(), size)
            && previous != size
        {
            return Err(format!(
                "sizes: unstable DWARF type key `{name}`: {previous} and {size} bytes"
            )
            .into());
        }
    }
    Ok(out)
}

fn reference(
    unit: &gimli::Unit<Reader<'_>>,
    value: gimli::AttributeValue<Reader<'_>>,
) -> Option<usize> {
    match value {
        gimli::AttributeValue::UnitRef(o) => o.to_debug_info_offset(&unit.header).map(|o| o.0),
        gimli::AttributeValue::DebugInfoRef(o) => Some(o.0),
        _ => None,
    }
}

fn layout(
    offset: usize,
    types: &BTreeMap<usize, Type>,
    visiting: &mut BTreeSet<usize>,
) -> Result<Option<(String, u64)>> {
    if !visiting.insert(offset) {
        return Err("sizes: cyclic DWARF layout".into());
    }
    let result = (|| {
        let Some(ty) = types.get(&offset) else {
            return Ok(None);
        };
        if ty.array {
            let Some(target) = ty.target else {
                return Err("sizes: array has no element type".into());
            };
            let Some((mut name, mut size)) = layout(target, types, visiting)? else {
                return Err("sizes: array element has no stable layout".into());
            };
            for length in ty.dimensions.iter().rev() {
                let Length::Of(count) = *length else {
                    return Ok(None);
                };
                size = size
                    .checked_mul(count)
                    .ok_or("sizes: array size overflow")?;
                name = format!("[{name}; {count}]");
            }
            return Ok(Some((name, size)));
        }
        match (&ty.name, ty.size) {
            (Some(name), Some(size)) => Ok(Some((name.clone(), size))),
            // An alias, as rustc writes `usize`, has the size of its target.
            (Some(name), None) if let Some(target) = ty.target => {
                Ok(layout(target, types, visiting)?.map(|(_, size)| (name.clone(), size)))
            }
            (None, Some(size)) if ty.composite && size >= TYPE_MIN_BYTES => Err(format!(
                "sizes: unnamed composite type at DIE {offset:#x}, {size} bytes"
            )
            .into()),
            _ => Ok(None),
        }
    })();
    visiting.remove(&offset);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn namespaces_generics_futures_and_arrays_keep_their_identity() {
        // Types of one name in two modules, a generic over each and two
        // instances of an async function (`fixtures/README.md`).
        let bytes = include_bytes!("../../fixtures/type-identities/fixture.elf");
        let file = Executable::read(bytes).unwrap();
        let types = read(&file).unwrap();
        for (name, bytes) in [
            ("fixture::alpha::State", 256),
            ("fixture::beta::State", 320),
            ("fixture::Generic<fixture::alpha::State>", 256),
            ("fixture::Generic<fixture::beta::State>", 320),
            ("[u8; 256]", 256),
            ("[u8; 320]", 320),
        ] {
            assert_eq!(types.get(name), Some(&bytes), "{name}: {types:?}");
        }
        // A slice, what `&[&str]` points to, has no size and no row.
        assert!(!types.keys().any(|name| name == "[&str]"), "{types:?}");
        for argument in ["256", "320"] {
            assert!(
                types
                    .keys()
                    .any(|name| name.contains("async_fn_env") && name.contains(argument)),
                "{types:?}"
            );
        }
    }
}
