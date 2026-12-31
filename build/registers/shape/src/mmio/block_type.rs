//! One block type file: loading, every check on its own, the elements it
//! expands to and its resolved review.

use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::{Index, Length};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oer_build_registers_evidence::NameOrigin;

use super::{
    Error, ErrorKind,
    source::{
        Command, DeclaredValues, Definitions, Dictionary, Field, FieldClass, FieldFamily, FlagSet,
        Group, Register, ReviewOverride, Space, TypeFile, Window,
    },
};
use crate::review::{
    OPAQUE_SUFFIX, Position, ReviewAnnotation, opaque_position_name,
    review_annotation_is_assertion, validate_naming,
};

/// Where a check runs: the file and the evidence catalogs' source IDs.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub path: &'a Path,
    pub evidence: &'a BTreeSet<String>,
}

impl Context<'_> {
    pub fn error(&self, entity: impl Into<String>, kind: ErrorKind) -> Error {
        Error::new(self.path, entity, kind)
    }

    /// Sources are nonempty, distinct, nonblank and defined in a catalog.
    pub fn sources(&self, entity: &str, sources: &[String]) -> Result<(), Error> {
        let mut seen = BTreeSet::new();
        if sources.is_empty()
            || sources
                .iter()
                .any(|source| source.trim().is_empty() || !seen.insert(source))
        {
            return Err(self.error(entity, ErrorKind::InvalidSources));
        }
        if let Some(unknown) = sources
            .iter()
            .find(|source| !self.evidence.contains(source.as_str()))
        {
            return Err(self.error(entity, ErrorKind::UnknownSource(unknown.clone())));
        }
        Ok(())
    }
}

/// Bound both record overhead and owned text before materializing repetitions.
/// Separate budgets cover all included types and all expanded chip relations.
#[derive(Default)]
pub struct ExpansionBudget {
    records: u64,
    text: u64,
}

impl ExpansionBudget {
    pub fn include(
        &mut self,
        context: Context<'_>,
        entity: &str,
        count: u64,
        records: u64,
        text: u64,
    ) -> Result<(), Error> {
        self.records = self.records.saturating_add(count.saturating_mul(records));
        self.text = self.text.saturating_add(count.saturating_mul(text));
        let exceeded = if self.records > 65_536 {
            Some("65,536 expanded records")
        } else if self.text > 64 * 1024 * 1024 {
            Some("64 MiB of expanded text")
        } else {
            None
        };
        if let Some(limit) = exceeded {
            return Err(context.error(entity, ErrorKind::ExpansionLimit(limit)));
        }
        Ok(())
    }
}

/// A name: `UPPER_SNAKE` from a letter, with exactly one `%s` where
/// `indexed`, and none otherwise.
pub fn check_name(name: &str, indexed: bool) -> Result<(), ErrorKind> {
    let placeholders = name.matches("%s").count();
    if placeholders != usize::from(indexed) {
        return Err(ErrorKind::InvalidName(if indexed {
            format!("{name:?} must hold exactly one %s")
        } else {
            format!("{name:?} holds %s but repeats nothing")
        }));
    }
    let plain = name.replace("%s", "0");
    let valid = plain.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && plain
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(ErrorKind::InvalidName(format!(
            "{name:?} is not UPPER_SNAKE starting with a letter"
        )))
    }
}

/// `"n"` or `"high:low"` as (low, width): the shape's reading
/// (`crate::bits::parse`), its refusal a model error.
pub fn parse_bits(bits: &str) -> Result<(Index<32>, Length<32>), ErrorKind> {
    crate::bits::parse(bits).map_err(|reason| ErrorKind::FieldBits {
        bits: bits.to_owned(),
        reason: reason.to_owned(),
    })
}

/// The bits of a field `width` wide from bit `low`.
pub fn mask(low: Index<32>, width: Length<32>) -> u64 {
    u64::from(crate::bits::ones(bits(width))).wrapping_shl(low.to_u32())
}

fn fits(value: u32, width: Length<32>) -> bool {
    u64::from(value) >> width.to_u8() == 0
}

/// A width of one bit.
pub const ONE_BIT: Length<32> = Length::constant::<1>();

/// A width's bits as a number, for arithmetic and the generated text.
pub fn bits(width: Length<32>) -> u32 {
    crate::bits::count(width)
}

/// A register width's bytes.
pub fn bytes(width: Length<32>) -> u32 {
    bits(width) / 8
}

/// One element of a type: a register, one `dim` element or one register
/// of one group element.
#[derive(Clone, Debug)]
pub struct Element {
    /// The template key: `REGISTER` or `GROUP.REGISTER`, `%s` included.
    pub key: String,
    /// The expanded name below the instance: `REGISTER`, `REGCLK_1`, `T1.CONFIG`.
    pub name: String,
    /// From the block's base.
    pub offset: Offset,
    /// Bits.
    pub width: Length<32>,
    /// The group template the element repeats in, if any.
    pub group: Option<String>,
}

impl Element {
    /// The offset just past its last byte: none past 32 bits of the block.
    pub fn end(&self) -> Option<Offset> {
        self.offset.checked_add(Offset::new(bytes(self.width)))
    }
}

/// A validated block type.
#[derive(Clone, Debug)]
pub struct BlockType {
    pub path: PathBuf,
    pub file: TypeFile,
    /// Every register template by key.
    pub templates: BTreeMap<String, Register>,
    /// Every element, in offset order.
    pub elements: Vec<Element>,
    /// The resolved review of every template register (`KEY`) and field
    /// (`KEY.FIELD`).
    pub reviews: BTreeMap<String, ReviewAnnotation>,
}

impl BlockType {
    pub fn name(&self) -> &str {
        &self.file.header.name
    }

    pub fn space(&self) -> Space {
        self.file.header.space
    }

    /// Check the type file at `path`, whose text is `text`: every number
    /// in it a number, no symbol of a chip's facts left.
    ///
    /// # Errors
    ///
    /// The rule it breaks.
    pub fn read(
        path: &Path,
        text: &str,
        evidence: &BTreeSet<String>,
        budget: &mut ExpansionBudget,
        definitions: &Definitions,
    ) -> Result<Self, Error> {
        let mut file: TypeFile = toml_edit::de::from_str(text)
            .map_err(|error| Error::new(path, "", ErrorKind::Parse(error.to_string())))?;
        let context = Context { path, evidence };
        resolve_dictionaries(context, &mut file, definitions)?;
        fields(&mut file, path)?;
        Self::check(context, path.to_owned(), file, budget)
    }

    fn check(
        context: Context<'_>,
        path: PathBuf,
        file: TypeFile,
        budget: &mut ExpansionBudget,
    ) -> Result<Self, Error> {
        let name = file.header.name.clone();
        check_name(&name, false).map_err(|kind| context.error(&name, kind))?;
        if file.header.description.trim().is_empty() {
            return Err(context.error(&name, ErrorKind::MissingDescription));
        }
        context.sources(&name, &file.header.sources)?;
        let space = file.header.space;
        let mut geometry = BTreeSet::new();
        for value in &file.geometry {
            let entity = format!("{name}.{}", value.name);
            check_name(&value.name, false).map_err(|kind| context.error(&entity, kind))?;
            if value.value == 0 || !geometry.insert(&value.name) {
                return Err(context.error(
                    &entity,
                    ErrorKind::Values("geometry must be positive with unique names".to_owned()),
                ));
            }
            context.sources(&entity, &value.sources)?;
        }

        let mut outputs = BTreeSet::new();
        for output in &file.interrupt_outputs {
            let entity = format!("{name}.{}", output.name);
            check_name(&output.name, false).map_err(|kind| context.error(&entity, kind))?;
            if !outputs.insert(output.name.as_str()) {
                return Err(context.error(
                    &entity,
                    ErrorKind::Duplicate(format!("interrupt output {}", output.name)),
                ));
            }
            context.sources(&entity, &output.sources)?;
        }

        let mut templates = BTreeMap::new();
        let mut top = BTreeSet::new();
        for register in &file.registers {
            let entity = format!("{name}.{}", register.name);
            check_register(context, space, &entity, register)?;
            if !top.insert(register.name.as_str()) {
                return Err(context.error(
                    &entity,
                    ErrorKind::Duplicate(format!("register {}", register.name)),
                ));
            }
            templates.insert(register.name.clone(), register.clone());
        }
        for group in &file.groups {
            let entity = format!("{name}.{}", group.name);
            check_group(context, space, &entity, group)?;
            if !top.insert(group.name.as_str()) {
                return Err(context.error(
                    &entity,
                    ErrorKind::Duplicate(format!("register or group {}", group.name)),
                ));
            }
            for register in &group.registers {
                templates.insert(
                    format!("{}.{}", group.name, register.name),
                    register.clone(),
                );
            }
        }

        let count = preflight_elements(context, &file, budget)?;
        let elements = elements(context, &file, space, count)?;
        check_elements(context, space, &name, &elements)?;
        check_group_spans(context, &name, &file.groups, &elements)?;
        check_commands(context, &name, &file.commands, &templates)?;
        check_doorbells(context, &name, &file, &templates)?;
        let reviews = resolve_reviews(context, &file, &templates)?;
        Ok(Self {
            path,
            file,
            templates,
            elements,
            reviews,
        })
    }
}

/// Every field family as its elements, each a field of its own.
fn fields(file: &mut TypeFile, path: &Path) -> Result<(), Error> {
    if file
        .groups
        .iter()
        .any(|g| g.registers.iter().any(|r| !r.element_resets.is_empty()))
    {
        return Err(Error::new(
            path,
            "element-resets",
            ErrorKind::Dim("per-element resets belong to top-level register families".into()),
        ));
    }
    for register in file
        .registers
        .iter_mut()
        .chain(file.groups.iter_mut().flat_map(|g| g.registers.iter_mut()))
    {
        let mut expanded = Vec::new();
        for field in std::mem::take(&mut register.fields) {
            let Some(dim) = field.dim else {
                expanded.push(field);
                continue;
            };
            check_name(&field.name, true).map_err(|e| Error::new(path, &field.name, e))?;
            if !matches!(field.class, FieldClass::Plain | FieldClass::ReadOnly)
                || field.pointer.is_some()
                || field.write_range.is_some()
                || field.value_range.is_some()
            {
                return Err(Error::new(
                    path,
                    &field.name,
                    ErrorKind::Dim("a field family has plain or read-only lanes, without an address or a range".into()),
                ));
            }
            let (low, width) =
                parse_bits(&field.bits).map_err(|e| Error::new(path, &field.name, e))?;
            if dim.count == 0 || dim.count > 32 || dim.stride == 0 {
                return Err(Error::new(
                    path,
                    &field.name,
                    ErrorKind::Dim("a field family has 1..=32 nonoverlapping elements".into()),
                ));
            }
            for index in 0..dim.count {
                let low = i64::from(low.to_u32())
                    .saturating_add(i64::from(index).saturating_mul(i64::from(dim.stride)));
                let end = low.saturating_add(i64::from(bits(width)));
                if low < 0 || end > 32 {
                    return Err(Error::new(
                        path,
                        &field.name,
                        ErrorKind::Dim("field family lies outside its word".into()),
                    ));
                }
                let mut element = field.clone();
                element.name = field.name.replace("%s", &index.to_string());
                element.bits = format!("{}:{low}", end.saturating_sub(1));
                element.dim = None;
                element.family = Some(FieldFamily {
                    name: field.name.clone(),
                    index,
                    count: dim.count,
                    stride: dim.stride,
                });
                expanded.push(element);
            }
        }
        register.fields = expanded;
    }
    Ok(())
}

/// Check the type's dictionaries and flag sets and give every field its values: its own
/// list, or the dictionary or the set it names. A field never names a dictionary and
/// lists values, names no dictionary the type lacks, and has the
/// dictionary's width.
fn resolve_dictionaries(
    context: Context<'_>,
    file: &mut TypeFile,
    definitions: &Definitions,
) -> Result<(), Error> {
    let name = file.header.name.clone();
    let mut dictionaries = BTreeMap::new();
    for dictionary in &file.dictionaries {
        let entity = format!("{name}.{}", dictionary.name);
        let fail = |kind| context.error(&entity, kind);
        check_dictionary(context, &entity, dictionary)?;
        if definitions
            .dictionaries
            .iter()
            .any(|chip| chip.name == dictionary.name)
        {
            return Err(fail(ErrorKind::Duplicate(format!(
                "dictionary {}, also the chip's: one definition",
                dictionary.name
            ))));
        }
        if dictionaries
            .insert(dictionary.name.clone(), dictionary)
            .is_some()
        {
            return Err(fail(ErrorKind::Duplicate(format!(
                "dictionary {}",
                dictionary.name
            ))));
        }
    }
    let mut sets = BTreeMap::new();
    for flags in &file.flags {
        let entity = format!("{name}.{}", flags.name);
        check_flags(context, &entity, flags)?;
        for taken in [&flags.name, &flags.flag] {
            let twice = sets.contains_key(taken)
                || dictionaries.contains_key(taken)
                || definitions
                    .dictionaries
                    .iter()
                    .any(|chip| chip.name == *taken)
                || definitions
                    .flags
                    .iter()
                    .any(|chip| chip.name == *taken || chip.flag == *taken);
            if twice {
                return Err(context.error(
                    &entity,
                    ErrorKind::Duplicate(format!(
                        "{taken}, a dictionary's or a flag set's: one definition"
                    )),
                ));
            }
            sets.insert(taken.clone(), flags);
        }
    }
    let registers = file
        .registers
        .iter_mut()
        .map(|register| (String::new(), register));
    let grouped = file.groups.iter_mut().flat_map(|group| {
        let prefix = format!("{}.", group.name);
        group
            .registers
            .iter_mut()
            .map(move |register| (prefix.clone(), register))
    });
    for (prefix, register) in registers.chain(grouped) {
        for field in &mut register.fields {
            let entity = format!("{name}.{prefix}{}.{}", register.name, field.name);
            if let Some(set) = &field.declared_flags {
                let chip = definitions.flags.iter().find(|flags| flags.name == *set);
                let own = sets.get(set).copied().filter(|flags| flags.name == *set);
                let Some(flags) = own.or(chip) else {
                    return Err(context.error(
                        &entity,
                        ErrorKind::Values(format!(
                            "names no flag set of the type or the chip: {set}"
                        )),
                    ));
                };
                let (_, field_width) =
                    parse_bits(&field.bits).map_err(|kind| context.error(&entity, kind))?;
                if field_width != flags.width
                    || !matches!(&field.declared_values, DeclaredValues::List(values) if values.is_empty())
                    || field.write_values_only
                    || field.write_range.is_some()
                    || field.class != FieldClass::Plain
                {
                    return Err(context.error(
                        &entity,
                        ErrorKind::Values(format!(
                            "holds the flag set {set}: a plain field of its width, with no values or write constraint"
                        )),
                    ));
                }
                field.chip_flags = chip.is_some();
                field.flags = Some(flags.clone());
                continue;
            }
            match &field.declared_values {
                DeclaredValues::List(values) => field.values = values.clone(),
                DeclaredValues::Dictionary(reference) => {
                    let chip = definitions
                        .dictionaries
                        .iter()
                        .find(|dictionary| dictionary.name == reference.dictionary);
                    let Some(dictionary) =
                        dictionaries.get(&reference.dictionary).copied().or(chip)
                    else {
                        return Err(context.error(
                            &entity,
                            ErrorKind::Values(format!(
                                "names no dictionary of the type or the chip: {}",
                                reference.dictionary
                            )),
                        ));
                    };
                    field.chip_dictionary = chip.is_some();
                    let (_, field_width) =
                        parse_bits(&field.bits).map_err(|kind| context.error(&entity, kind))?;
                    if field_width != dictionary.width {
                        return Err(context.error(
                            &entity,
                            ErrorKind::Values(format!(
                                "is {} bits wide; the dictionary {} is {}",
                                field_width.get(),
                                dictionary.name,
                                dictionary.width.get()
                            )),
                        ));
                    }
                    field.values = dictionary.values.clone();
                    field.dictionary = Some(dictionary.name.clone());
                }
            }
        }
    }
    Ok(())
}

/// A dictionary's own rules: a name, a description, sources, a width of 1
/// to 32 bits and distinct named values that fit it.
pub fn check_dictionary(
    context: Context<'_>,
    entity: &str,
    dictionary: &Dictionary,
) -> Result<(), Error> {
    let fail = |kind| context.error(entity, kind);
    check_name(&dictionary.name, false).map_err(fail)?;
    if dictionary.description.trim().is_empty() {
        return Err(fail(ErrorKind::MissingDescription));
    }
    context.sources(entity, &dictionary.sources)?;
    if dictionary.width == Length::ZERO || dictionary.values.is_empty() {
        return Err(fail(ErrorKind::Values(
            "a dictionary has a width of 1 to 32 bits and values".to_owned(),
        )));
    }
    let mut names = BTreeSet::new();
    for value in &dictionary.values {
        check_name(&value.name, false).map_err(fail)?;
        if !names.insert(value.name.as_str()) || !fits(value.value, dictionary.width) {
            return Err(fail(ErrorKind::Values(format!(
                "value {} is named twice or wider than the dictionary",
                value.name
            ))));
        }
        context.sources(entity, &value.sources)?;
    }
    Ok(())
}

/// A flag set's own rules: names for the set and its flag, a description,
/// sources, a width of 1 to 32 bits and distinct named bits inside it.
pub fn check_flags(context: Context<'_>, entity: &str, flags: &FlagSet) -> Result<(), Error> {
    let fail = |kind| context.error(entity, kind);
    check_name(&flags.name, false).map_err(fail)?;
    check_name(&flags.flag, false).map_err(fail)?;
    if flags.description.trim().is_empty() {
        return Err(fail(ErrorKind::MissingDescription));
    }
    context.sources(entity, &flags.sources)?;
    if flags.width == Length::ZERO || flags.bits.is_empty() || flags.name == flags.flag {
        return Err(fail(ErrorKind::Values(
            "a flag set has a width of 1 to 32 bits, flags and a flag name of its own".to_owned(),
        )));
    }
    let mut names = BTreeSet::new();
    let mut bits = BTreeSet::new();
    for flag in &flags.bits {
        check_name(&flag.name, false).map_err(fail)?;
        if !names.insert(flag.name.as_str())
            || !bits.insert(flag.bit)
            || flag.bit.get() >= flags.width.get()
        {
            return Err(fail(ErrorKind::Values(format!(
                "flag {} is named twice, shares a bit or lies outside the set",
                flag.name
            ))));
        }
        context.sources(entity, &flag.sources)?;
    }
    Ok(())
}

fn register_width(space: Space, register: &Register) -> Length<32> {
    register.width.unwrap_or_else(|| space.default_width())
}

fn check_register(
    context: Context<'_>,
    space: Space,
    entity: &str,
    register: &Register,
) -> Result<(), Error> {
    let fail = |kind| context.error(entity, kind);
    check_name(&register.name, register.dim.is_some()).map_err(fail)?;
    let width = register_width(space, register);
    let allowed: &[u32] = match space {
        Space::Mmio => &[8, 16, 32],
        Space::ByteRegisters => &[8],
    };
    if !allowed.contains(&bits(width)) {
        return Err(fail(ErrorKind::RegisterGeometry(format!(
            "a {} register is {allowed:?} bits wide, not {}",
            space.label(),
            bits(width)
        ))));
    }
    let size = bytes(width);
    if !register.offset.is_multiple_of(size) {
        return Err(fail(ErrorKind::RegisterGeometry(format!(
            "offset {:#x} is not aligned to the register's {size} bytes",
            register.offset
        ))));
    }
    if let Some(dim) = register.dim
        && (dim.count == 0
            || dim.first.checked_add(dim.count.saturating_sub(1)).is_none()
            || dim.stride < size
            || !dim.stride.is_multiple_of(size))
    {
        return Err(fail(ErrorKind::Dim(format!(
            "count {} must be at least 1 and stride {:#x} a nonzero multiple of {size} bytes",
            dim.count, dim.stride
        ))));
    }

    if !register.element_resets.is_empty()
        && register
            .dim
            .is_none_or(|dim| dim.count as usize != register.element_resets.len())
    {
        return Err(fail(ErrorKind::Dim(
            "element-resets must cover the complete register family".into(),
        )));
    }
    let mut names = BTreeSet::new();
    let mut taken: Vec<(u64, &str)> = Vec::new();
    for field in &register.fields {
        let field_entity = format!("{entity}.{}", field.name);
        let fail = |kind| context.error(&field_entity, kind);
        check_name(&field.name, false).map_err(fail)?;
        if !names.insert(field.name.as_str()) {
            return Err(fail(ErrorKind::Duplicate(format!("field {}", field.name))));
        }
        let (low, field_width) = parse_bits(&field.bits).map_err(fail)?;
        if low.to_u32().saturating_add(bits(field_width)) > bits(width) {
            return Err(fail(ErrorKind::FieldBits {
                bits: field.bits.clone(),
                reason: format!("outside the {}-bit register", bits(width)),
            }));
        }
        let field_mask = mask(low, field_width);
        if let Some((_, other)) = taken.iter().find(|(other, _)| other & field_mask != 0) {
            return Err(fail(ErrorKind::FieldOverlap((*other).to_owned())));
        }
        taken.push((field_mask, field.name.as_str()));
        check_values(field, field_width).map_err(fail)?;
        if let Some(window) = &field.window {
            check_window(field, field_width, window).map_err(fail)?;
            context.sources(&field_entity, &window.sources)?;
        }
        if let Some(reads) = &field.reads {
            if !field.class.readable() {
                return Err(fail(ErrorKind::Values(
                    "`reads` on a field whose class has no read".into(),
                )));
            }
            if !fits(reads.value, field_width) {
                return Err(fail(ErrorKind::Values(format!(
                    "`reads` gives {:#x}, wider than the field",
                    reads.value
                ))));
            }
            context.sources(&field_entity, &reads.sources)?;
        }
        for value in &field.values {
            if !value.sources.is_empty() {
                context.sources(&field_entity, &value.sources)?;
            }
        }
        if let Some(range) = &field.value_range {
            context.sources(&field_entity, &range.sources)?;
        }
    }

    if let Some(reserved) = &register.reserved {
        let reserved_mask = u64::from(reserved.mask);
        if reserved.mask == 0 || !fits(reserved.mask, width) {
            return Err(fail(ErrorKind::Reserved(format!(
                "{:#x} is zero or wider than the register",
                reserved.mask
            ))));
        }
        if let Some((_, field)) = taken.iter().find(|(field, _)| field & reserved_mask != 0) {
            return Err(fail(ErrorKind::Reserved(format!("overlaps field {field}"))));
        }
        context.sources(entity, &reserved.sources)?;
    }

    for reset in register.reset.iter().chain(&register.element_resets) {
        let reset_mask = reset.mask.unwrap_or(crate::bits::ones(bits(width)));
        if !fits(reset.value, width) || !fits(reset_mask, width) || reset.value & !reset_mask != 0 {
            return Err(fail(ErrorKind::Reset(format!(
                "value {:#x} and mask {reset_mask:#x} must fit the register, the value within the mask",
                reset.value
            ))));
        }
    }

    if let Some(reserved) = &register.reserved {
        let common = register.reset.map_or(0, |reset| {
            reset.value & reset.mask.unwrap_or(u32::MAX) & reserved.mask
        });
        if register
            .element_resets
            .iter()
            .any(|reset| (reset.value & reset.mask.unwrap_or(u32::MAX) & reserved.mask) != common)
        {
            return Err(fail(ErrorKind::Reset(
                "family elements must share the template's reserved-bit reset image".into(),
            )));
        }
    }

    check_store_without_read(context, entity, register, width)?;
    if let Some(stands) = &register.stands_through_reset {
        context.sources(entity, &stands.sources)?;
    }
    check_stored_whole(context, entity, register, width)?;
    check_ports(context, entity, register)?;

    if let Some(read_safe) = &register.read_safe {
        if space != Space::ByteRegisters {
            return Err(fail(ErrorKind::ByteRegistersOnly("read-safe")));
        }
        if read_safe.epoch.trim().is_empty()
            || read_safe
                .comparison_mask
                .is_some_and(|comparison| comparison == 0 || !fits(comparison, width))
        {
            return Err(fail(ErrorKind::ReadSafe(
                "needs an epoch and a nonzero comparison mask within the register".to_owned(),
            )));
        }
        if register.read_side_effect.is_some()
            || register.fifo.is_some()
            || register
                .fields
                .iter()
                .any(|field| field.class == FieldClass::ReadClears)
        {
            return Err(fail(ErrorKind::ReadSafe(
                "a read of this register changes the hardware".to_owned(),
            )));
        }
        let mut readable = 0u64;
        let mut described = 0u64;
        for field in &register.fields {
            let (low, width) = parse_bits(&field.bits).map_err(fail)?;
            let bits = mask(low, width);
            described |= bits;
            if field.class.readable() {
                readable |= bits;
            }
        }
        let comparison = read_safe.comparison_mask.map_or(described, u64::from);
        if readable == 0 || comparison & !readable != 0 {
            return Err(fail(ErrorKind::ReadSafe(
                "qualification needs readable fields and may compare only readable bits".to_owned(),
            )));
        }
        context.sources(entity, &read_safe.sources)?;
    }

    if !register.views.is_empty() && space != Space::ByteRegisters {
        return Err(fail(ErrorKind::ByteRegistersOnly("a view")));
    }
    for view in &register.views {
        let view_entity = format!("{entity}.{}", view.name);
        let fail = |kind| context.error(&view_entity, kind);
        check_name(&view.name, false).map_err(fail)?;
        if !names.insert(view.name.as_str()) {
            return Err(fail(ErrorKind::Duplicate(format!(
                "field or view {}",
                view.name
            ))));
        }
        let Some(field) = register
            .fields
            .iter()
            .find(|field| field.name == view.field)
        else {
            return Err(fail(ErrorKind::View(format!(
                "field {} is not in the register",
                view.field
            ))));
        };
        let (field_low, field_width) = parse_bits(&field.bits).map_err(fail)?;
        let (low, view_width) = parse_bits(&view.bits).map_err(fail)?;
        let field_mask = mask(field_low, field_width);
        let view_mask = mask(low, view_width);
        if view_mask & !field_mask != 0 || view_mask == field_mask {
            return Err(fail(ErrorKind::View(format!(
                "bits {} are no strict subrange of {}",
                view.bits, field.name
            ))));
        }
        context.sources(&view_entity, &view.sources)?;
    }
    Ok(())
}

/// A window is a slice of an unsigned quantity: the field lies inside the
/// quantity and is not all of it, and is written by a plain setter of its
/// own (no values, range, pointer, family or flags).
fn check_window(field: &Field, width: Length<32>, window: &Window) -> Result<(), ErrorKind> {
    let width = u32::from(width.to_u8());
    let fits = window
        .from
        .checked_add(width)
        .is_some_and(|top| top <= window.quantity.width());
    let slice = window.from > 0 || width < window.quantity.width();
    if !fits || !slice || window.quantity.signed() || window.quantity.width() < 16 {
        return Err(ErrorKind::Values(format!(
            "a window from bit {} of a {} is a slice of an unsigned quantity of 16 to 64 bits holding the {width}-bit field",
            window.from,
            window.quantity.name()
        )));
    }
    if !field.values.is_empty()
        || field.write_range.is_some()
        || field.write_values_only
        || field.pointer.is_some()
        || field.family.is_some()
        || field.declared_flags.is_some()
        || !field.class.written()
    {
        return Err(ErrorKind::Values(
            "a window is on a written field with no values, range, pointer, family or flags"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Named values and write constraints fit the field and name a writable
/// class.
fn check_values(field: &Field, width: Length<32>) -> Result<(), ErrorKind> {
    let invalid = |reason: String| Err(ErrorKind::Values(reason));
    let mut names = BTreeSet::new();
    for value in &field.values {
        check_name(&value.name, false)?;
        if !names.insert(value.name.as_str()) {
            return invalid(format!("value {} is named twice", value.name));
        }
        if !fits(value.value, width) {
            return invalid(format!(
                "value {} ({:#x}) is wider than the field",
                value.name, value.value
            ));
        }
    }
    if let Some(range) = &field.value_range {
        if range.min > range.max || !fits(range.max, width) {
            return invalid("value-range is reversed or wider than the field".to_owned());
        }
        if field
            .values
            .iter()
            .any(|value| value.value < range.min || value.value > range.max)
            || field
                .write_range
                .is_some_and(|write| write.min < range.min || write.max > range.max)
        {
            return invalid("named values and write-range must lie inside value-range".to_owned());
        }
    }
    let constrained = field.write_range.is_some() || field.write_values_only;
    if constrained && !field.class.written() {
        return invalid(format!(
            "a {} field takes no write constraint",
            field.class.label()
        ));
    }
    if field.write_values_only && (field.values.is_empty() || field.write_range.is_some()) {
        return invalid("write-values-only needs values and no write-range".to_owned());
    }
    if let Some(range) = field.write_range
        && (range.min > range.max || !fits(range.max, width))
    {
        return invalid(format!(
            "write-range {:#x}..={:#x} is reversed or wider than the field",
            range.min, range.max
        ));
    }
    Ok(())
}

/// A register is at most one of a FIFO port, a data port and a register
/// whose read changes the hardware, each with its shape.
fn check_ports(context: Context<'_>, entity: &str, register: &Register) -> Result<(), Error> {
    let fail = |reason: &str| context.error(entity, ErrorKind::Port(reason.to_owned()));
    let ports = [
        register.fifo.as_ref(),
        register.data_port.as_ref(),
        register.read_side_effect.as_ref(),
    ];
    if ports.iter().flatten().count() > 1 {
        return Err(fail(
            "is at most one of fifo, data-port and read-side-effect",
        ));
    }
    if register.fifo.is_some()
        && (register.dim.is_some()
            || !matches!(register.fields.as_slice(),
                [field] if !matches!(field.class, FieldClass::WriteOneToClear | FieldClass::Unknown)))
    {
        return Err(fail(
            "a FIFO port is one register, no dim, with one field that is neither write-one-to-clear nor unknown",
        ));
    }
    if register.data_port.is_some()
        && !matches!(register.fields.as_slice(),
            [field] if matches!(field.class, FieldClass::Plain | FieldClass::HardwareWritten))
    {
        return Err(fail("a data port has one plain or hardware-written field"));
    }
    for port in ports.into_iter().flatten() {
        context.sources(entity, &port.sources)?;
    }
    Ok(())
}

/// A word stored whole: a store gives every field software writes a value and
/// keeps the read-only fields and the reserved bits as read, so each bit is
/// one or the other, and the read is free of effects. It is the form of a
/// word the hardware also changes; any other has its accessors. Each bit a
/// store gives has its two values named.
fn check_stored_whole(
    context: Context<'_>,
    entity: &str,
    register: &Register,
    width: Length<32>,
) -> Result<(), Error> {
    let Some(stored) = &register.stored_whole else {
        return Ok(());
    };
    let fail = |reason: String| context.error(entity, ErrorKind::StoredWhole(reason));
    if stored.reason.trim().is_empty() {
        return Err(fail("needs its reason".to_owned()));
    }
    context.sources(entity, &stored.sources)?;
    if register.fifo.is_some() || register.data_port.is_some() {
        return Err(fail("a port has its own store".to_owned()));
    }
    if register.read_side_effect.is_some() {
        return Err(fail(
            "its reserved bits are kept by a read, and a read changes it".to_owned(),
        ));
    }
    let mut accounted = register
        .reserved
        .as_ref()
        .map_or(0, |reserved| u64::from(reserved.mask));
    for field in &register.fields {
        let (low, field_width) =
            parse_bits(&field.bits).map_err(|kind| context.error(entity, kind))?;
        accounted |= mask(low, field_width);
        if !matches!(
            field.class,
            FieldClass::Plain
                | FieldClass::ReadOnly
                | FieldClass::WriteTrigger
                | FieldClass::SelfClearing
                | FieldClass::HardwareWritten
        ) || field.pointer.is_some()
            || field.family.is_some()
        {
            return Err(fail(format!(
                "a store gives {} no value: it is {}, an address or an indexed field",
                field.name,
                field.class.label()
            )));
        }
    }
    // The store reads as a list of its fields, so a bit of it reads by
    // name: several `bool`s side by side say nothing.
    for field in &register.fields {
        let (_, field_width) =
            parse_bits(&field.bits).map_err(|kind| context.error(entity, kind))?;
        if field.class != FieldClass::ReadOnly && field_width == ONE_BIT && field.values.len() != 2
        {
            return Err(fail(format!(
                "a store names what the bit {} says: its zero and its one need their values",
                field.name
            )));
        }
    }
    let unnamed = u64::from(crate::bits::ones(bits(width))) & !accounted;
    if unnamed != 0 {
        return Err(fail(format!(
            "the bits {unnamed:#x} are no field and not reserved, so a store would give them no value"
        )));
    }
    if !register.fields.iter().any(|field| {
        matches!(
            field.class,
            FieldClass::SelfClearing | FieldClass::HardwareWritten
        )
    }) {
        return Err(fail(
            "the hardware changes none of its fields: a read-modify-write writes it".to_owned(),
        ));
    }
    Ok(())
}

/// A store without a read beside a read-modify-write: nothing of the word is
/// kept, so every bit is a field, an opaque one where its meaning is unknown,
/// and every field is a plain one, which a store gives its value.
fn check_store_without_read(
    context: Context<'_>,
    entity: &str,
    register: &Register,
    width: Length<32>,
) -> Result<(), Error> {
    let Some(store) = &register.store_without_read else {
        return Ok(());
    };
    let fail = |reason: String| context.error(entity, ErrorKind::StoreWithoutRead(reason));
    context.sources(entity, &store.sources)?;
    if register.stored_whole.is_some() {
        return Err(fail(
            "the word is stored whole, its other bits kept as read: it has one store".to_owned(),
        ));
    }
    if register.fifo.is_some() || register.data_port.is_some() {
        return Err(fail("a port has its own store".to_owned()));
    }
    if register.read_side_effect.is_some() {
        return Err(fail(
            "a read changes the word, so it has no read-modify-write to stand beside".to_owned(),
        ));
    }
    let mut named = 0;
    for field in &register.fields {
        let (low, field_width) =
            parse_bits(&field.bits).map_err(|kind| context.error(entity, kind))?;
        named |= mask(low, field_width);
        if field.class != FieldClass::Plain || field.family.is_some() {
            return Err(fail(format!(
                "a store gives {} no value: it is {} or an indexed field",
                field.name,
                field.class.label()
            )));
        }
    }
    let unnamed = u64::from(crate::bits::ones(bits(width))) & !named;
    if unnamed != 0 {
        return Err(fail(format!(
            "the bits {unnamed:#x} are no field: nothing keeps them, so the store must give them a value"
        )));
    }
    Ok(())
}

fn check_group(
    context: Context<'_>,
    space: Space,
    entity: &str,
    group: &Group,
) -> Result<(), Error> {
    let fail = |kind| context.error(entity, kind);
    check_name(&group.name, true).map_err(fail)?;
    if group.count < 2 || group.registers.is_empty() {
        return Err(fail(ErrorKind::Group(
            "needs a count of at least 2 and registers".to_owned(),
        )));
    }
    let mut names = BTreeSet::new();
    let mut span = 0u64;
    for register in &group.registers {
        let register_entity = format!("{entity}.{}", register.name);
        check_register(context, space, &register_entity, register)?;
        let size = bytes(register_width(space, register));
        if !group.offset.is_multiple_of(size) || !group.stride.is_multiple_of(size) {
            return Err(context.error(
                &register_entity,
                ErrorKind::Group(format!(
                    "offset and stride must preserve the member's {size}-byte alignment"
                )),
            ));
        }
        if !names.insert(register.name.as_str()) {
            return Err(context.error(
                &register_entity,
                ErrorKind::Duplicate(format!("register {}", register.name)),
            ));
        }
        let repeat = register
            .dim
            .map_or(0, |dim| repeated(dim.count, dim.stride));
        let end = u64::from(register.offset)
            .saturating_add(repeat)
            .saturating_add(u64::from(bytes(register_width(space, register))));
        span = span.max(end);
    }
    if u64::from(group.stride) < span {
        return Err(fail(ErrorKind::Group(format!(
            "stride {:#x} is shorter than its registers' {span:#x} bytes",
            group.stride
        ))));
    }
    Ok(())
}

/// The bytes from a repetition's first element to its last one's start.
fn repeated(count: u32, stride: u32) -> u64 {
    u64::from(count.saturating_sub(1)).saturating_mul(u64::from(stride))
}

/// Check the last byte and total expansion cost without iterating repetitions.
fn preflight_elements(
    context: Context<'_>,
    file: &TypeFile,
    budget: &mut ExpansionBudget,
) -> Result<usize, Error> {
    let space = file.header.space;
    let mut count = 0usize;
    let mut include = |register: &Register, group: Option<&Group>| {
        let key = match group {
            Some(group) => format!("{}.{}", group.name, register.name),
            None => register.name.clone(),
        };
        let entity = format!("{}.{key}", file.header.name);
        let fail = || {
            context.error(
                &entity,
                ErrorKind::RegisterGeometry("repeated span overflows".to_owned()),
            )
        };
        let (base, group_repeat, groups) = group.map_or((0, 0, 1), |group| {
            (
                u64::from(group.offset),
                repeated(group.count, group.stride),
                u64::from(group.count),
            )
        });
        let (repeat, registers) = register.dim.map_or((0, 1), |dim| {
            (repeated(dim.count, dim.stride), u64::from(dim.count))
        });
        let end = base
            .checked_add(group_repeat)
            .and_then(|offset| offset.checked_add(u64::from(register.offset)))
            .and_then(|offset| offset.checked_add(repeat))
            .and_then(|offset| {
                offset.checked_add(u64::from(bytes(register_width(space, register))))
            })
            .ok_or_else(fail)?;
        if space == Space::ByteRegisters && end > 256 {
            return Err(context.error(
                &entity,
                ErrorKind::RegisterGeometry("repeated analog byte index is above 0xff".to_owned()),
            ));
        }
        let elements = groups.checked_mul(registers).ok_or_else(fail)?;
        // key, expanded name (up to two ten-digit indices), optional group.
        let text = (key.len() as u64)
            .saturating_mul(2)
            .saturating_add(group.map_or(0, |group| group.name.len() as u64))
            .saturating_add(22);
        budget.include(
            context,
            &entity,
            elements,
            (register.fields.len() as u64).saturating_add(1),
            text,
        )?;
        // The record budget fits `usize` on host targets.
        count = count.saturating_add(usize::try_from(elements).map_err(|_| fail())?);
        Ok(())
    };
    for register in &file.registers {
        include(register, None)?;
    }
    for group in &file.groups {
        for register in &group.registers {
            include(register, Some(group))?;
        }
    }
    Ok(count)
}

/// Every element of `file`, in offset order, after preflight bounded its cost.
fn elements(
    context: Context<'_>,
    file: &TypeFile,
    space: Space,
    count: usize,
) -> Result<Vec<Element>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|error| context.error(&file.header.name, ErrorKind::Allocation(error)))?;
    // The type file's offsets and strides, one step inside; an element past
    // 32 bits of its block is refused.
    let past = |entity: &str| {
        context.error(
            entity,
            ErrorKind::RegisterGeometry("an element lies past 32 bits of its block".to_owned()),
        )
    };
    let mut push = |key: String,
                    name: &str,
                    base: Offset,
                    prefix: &str,
                    group: Option<&str>,
                    register: &Register|
     -> Result<(), Error> {
        let group = group.map(str::to_owned);
        let width = register_width(space, register);
        let entity = format!("{prefix}{name}");
        let offset = base
            .checked_add(Offset::new(register.offset))
            .ok_or_else(|| past(&entity))?;
        let mut place = |name: String, offset: Offset| {
            let element = Element {
                key: key.clone(),
                name,
                offset,
                width,
                group: group.clone(),
            };
            element.end().ok_or_else(|| past(&element.name))?;
            out.push(element);
            Ok::<(), Error>(())
        };
        match register.dim {
            None => place(entity, offset)?,
            Some(dim) => {
                for index in 0..dim.count {
                    let at = Offset::new(dim.stride)
                        .checked_mul(index)
                        .and_then(|repeat| offset.checked_add(repeat))
                        .ok_or_else(|| past(&entity))?;
                    place(
                        format!(
                            "{prefix}{}",
                            name.replace("%s", &dim.first.wrapping_add(index).to_string())
                        ),
                        at,
                    )?;
                }
            }
        }
        Ok(())
    };
    for register in &file.registers {
        push(
            register.name.clone(),
            &register.name,
            Offset::new(0),
            "",
            None,
            register,
        )?;
    }
    for group in &file.groups {
        for index in 0..group.count {
            let base = Offset::new(group.stride)
                .checked_mul(index)
                .and_then(|repeat| Offset::new(group.offset).checked_add(repeat))
                .ok_or_else(|| past(&group.name))?;
            let prefix = format!("{}.", group.name.replace("%s", &index.to_string()));
            for register in &group.registers {
                push(
                    format!("{}.{}", group.name, register.name),
                    &register.name,
                    base,
                    &prefix,
                    Some(&group.name),
                    register,
                )?;
            }
        }
    }
    out.sort_by_key(|element| element.offset);
    Ok(out)
}

/// Expanded names are unique, no two words overlap and an analog byte's
/// index is below 256.
fn check_elements(
    context: Context<'_>,
    space: Space,
    name: &str,
    elements: &[Element],
) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    for element in elements {
        if !names.insert(element.name.as_str()) {
            return Err(context.error(
                format!("{name}.{}", element.name),
                ErrorKind::Duplicate(format!("expanded register {}", element.name)),
            ));
        }
    }
    for element in elements {
        let entity = format!("{name}.{}", element.name);
        if !element.offset.get().is_multiple_of(bytes(element.width)) {
            return Err(context.error(
                &entity,
                ErrorKind::RegisterGeometry("expanded offset is not naturally aligned".to_owned()),
            ));
        }
        // A group element's name and a register's name share one scope.
        if let Some((group, _)) = element.name.split_once('.')
            && names.contains(group)
        {
            return Err(context.error(
                &entity,
                ErrorKind::Duplicate(format!("register or group element {group}")),
            ));
        }
        if space == Space::ByteRegisters && element.end().is_none_or(|end| end > Offset::new(256)) {
            return Err(context.error(
                &entity,
                ErrorKind::RegisterGeometry(format!(
                    "analog byte index {:#x} is above 0xff",
                    element.offset
                )),
            ));
        }
    }
    for pair in elements.windows(2) {
        if let [first, second] = pair
            && first.end().is_none_or(|end| end > second.offset)
        {
            return Err(context.error(
                format!("{name}.{}", second.name),
                ErrorKind::WordOverlap {
                    offset: second.offset,
                    other: first.name.clone(),
                },
            ));
        }
    }
    Ok(())
}

/// A group occupies its whole span, from its first element's start to its
/// last element's end: no other register or group lies inside it.
fn check_group_spans(
    context: Context<'_>,
    name: &str,
    groups: &[Group],
    elements: &[Element],
) -> Result<(), Error> {
    let span = |group: &Group| {
        let members = elements
            .iter()
            .filter(|element| element.group.as_deref() == Some(group.name.as_str()));
        let start = Offset::new(group.offset);
        // Every element's end is within 32 bits: the elements' reading
        // refused any other.
        let end = members.filter_map(Element::end).max().unwrap_or(start);
        (start, end)
    };
    for group in groups {
        let (start, end) = span(group);
        if let Some(element) = elements.iter().find(|element| {
            element.group.as_deref() != Some(group.name.as_str())
                && element.offset < end
                && element.end().is_none_or(|element_end| element_end > start)
        }) {
            return Err(context.error(
                format!("{name}.{}", element.name),
                ErrorKind::WordOverlap {
                    offset: element.offset,
                    other: format!("group {}", group.name),
                },
            ));
        }
    }
    Ok(())
}

/// A command register's commands, qualifiers and held bits are each one
/// self-clearing bit of it, together every one; it holds no write trigger,
/// no field a read clears and no field of unknown class, and is no port.
fn check_commands(
    context: Context<'_>,
    name: &str,
    commands: &[Command],
    templates: &BTreeMap<String, Register>,
) -> Result<(), Error> {
    let mut registers = BTreeSet::new();
    for command in commands {
        let entity = format!("{name}.{}", command.register);
        let fail = |reason: String| context.error(&entity, ErrorKind::Command(reason));
        let Some(register) = templates.get(&command.register) else {
            return Err(fail(format!(
                "register {} is not in the type",
                command.register
            )));
        };
        if !registers.insert(command.register.as_str()) {
            return Err(context.error(
                &entity,
                ErrorKind::Duplicate(format!("command register {}", command.register)),
            ));
        }
        let named = command
            .commands
            .iter()
            .chain(&command.qualifiers)
            .chain(&command.held)
            .collect::<Vec<_>>();
        let distinct = named
            .iter()
            .map(|field| field.as_str())
            .collect::<BTreeSet<_>>();
        if command.commands.is_empty() || distinct.len() != named.len() {
            return Err(fail(
                "needs one or more commands and names each field once".to_owned(),
            ));
        }
        for field_name in &named {
            let field = register
                .fields
                .iter()
                .find(|field| &field.name == *field_name);
            let one_bit = field.is_some_and(|field| {
                field.class == FieldClass::SelfClearing
                    && parse_bits(&field.bits).is_ok_and(|(_, width)| width == ONE_BIT)
            });
            if !one_bit {
                return Err(fail(format!(
                    "{field_name} is not one self-clearing bit of the register"
                )));
            }
        }
        for field in &register.fields {
            let one_bit = parse_bits(&field.bits).is_ok_and(|(_, width)| width == ONE_BIT);
            if field.class == FieldClass::SelfClearing
                && one_bit
                && !distinct.contains(field.name.as_str())
            {
                return Err(fail(format!(
                    "self-clearing bit {} is not named a command, qualifier or held bit",
                    field.name
                )));
            }
            if matches!(
                field.class,
                FieldClass::WriteTrigger
                    | FieldClass::ReadClears
                    | FieldClass::ReadObserved
                    | FieldClass::Unknown
            ) {
                return Err(fail(format!(
                    "holds the {} field {}",
                    field.class.label(),
                    field.name
                )));
            }
        }
        if register.fifo.is_some()
            || register.data_port.is_some()
            || register.read_side_effect.is_some()
            || register.stored_whole.is_some()
        {
            return Err(fail(
                "is also a FIFO port, a data port, stored whole or has a read side effect"
                    .to_owned(),
            ));
        }
        context.sources(&entity, &command.sources)?;
    }
    Ok(())
}

/// A doorbell is one self-clearing bit of a register that is no command
/// register, FIFO, data port or word a read changes, and whose other
/// fields a read-modify-write may write back: plain, read-only or
/// write-trigger ones (a trigger is written zero).
fn check_doorbells(
    context: Context<'_>,
    name: &str,
    file: &TypeFile,
    templates: &BTreeMap<String, Register>,
) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for doorbell in &file.doorbells {
        let entity = format!("{name}.{}.{}", doorbell.register, doorbell.field);
        let fail = |reason: &str| context.error(&entity, ErrorKind::Doorbell(reason.to_owned()));
        let register = templates
            .get(&doorbell.register)
            .ok_or_else(|| fail("its register is not in the type"))?;
        if !seen.insert((doorbell.register.as_str(), doorbell.field.as_str())) {
            return Err(context.error(&entity, ErrorKind::Duplicate(entity.clone())));
        }
        let one_bit = register.fields.iter().any(|field| {
            field.name == doorbell.field
                && field.class == FieldClass::SelfClearing
                && parse_bits(&field.bits).is_ok_and(|(_, width)| width == ONE_BIT)
        });
        if !one_bit {
            return Err(fail("is not one self-clearing bit of its register"));
        }
        if file
            .commands
            .iter()
            .any(|command| command.register == doorbell.register)
            || register.fifo.is_some()
            || register.data_port.is_some()
            || register.read_side_effect.is_some()
            || register.stored_whole.is_some()
        {
            return Err(fail(
                "its register is a command register, a FIFO or data port or stored whole, or a read changes it",
            ));
        }
        if register.fields.iter().any(|field| {
            field.name != doorbell.field
                && !matches!(
                    field.class,
                    FieldClass::Plain | FieldClass::ReadOnly | FieldClass::WriteTrigger
                )
        }) {
            return Err(fail(
                "its register holds a field a read-modify-write cannot write back",
            ));
        }
        context.sources(&entity, &doorbell.sources)?;
    }
    Ok(())
}

/// One reviewable entity of the type: its key, whether its name is opaque
/// and the positional name an opaque one must carry.
struct ReviewEntity {
    key: String,
    opaque: bool,
    position: String,
}

fn review_entities(
    context: Context<'_>,
    file: &TypeFile,
    templates: &BTreeMap<String, Register>,
) -> Result<Vec<ReviewEntity>, Error> {
    let space = file.header.space;
    let group_offsets =
        file.groups
            .iter()
            .flat_map(|group| {
                group.registers.iter().map(move |register| {
                    (format!("{}.{}", group.name, register.name), group.offset)
                })
            })
            .collect::<BTreeMap<_, _>>();
    let mut out = Vec::new();
    for (key, register) in templates {
        let offset = group_offsets
            .get(key)
            .copied()
            .unwrap_or(0)
            .checked_add(register.offset)
            .ok_or_else(|| {
                context.error(
                    format!("{}.{key}", file.header.name),
                    ErrorKind::RegisterGeometry(
                        "the first group member's offset exceeds u32".to_owned(),
                    ),
                )
            })?;
        let position = match space {
            Space::Mmio => {
                opaque_position_name(Position::Register { offset }, register.dim.is_some())
            }
            Space::ByteRegisters => format!("BYTE_{offset:02X}{}", OPAQUE_SUFFIX),
        };
        out.push(ReviewEntity {
            key: key.clone(),
            opaque: register.name.ends_with(OPAQUE_SUFFIX),
            position,
        });
        for field in &register.fields {
            let (low, width) = parse_bits(&field.bits).map_or((0, 0), |(low, width)| {
                (low.to_u32(), u32::from(width.to_u8()))
            });
            out.push(ReviewEntity {
                key: format!("{key}.{}", field.name),
                opaque: field.name.ends_with(OPAQUE_SUFFIX),
                position: opaque_position_name(Position::Field { offset: low, width }, false),
            });
        }
    }
    Ok(out)
}

/// Every register's and field's review: its default (`[review]`, or
/// `[review.opaque]` with naming `opaque` for an `*_OPAQUE` name) with its
/// override's keys, each of which differs from the default; complete,
/// cited and named by the naming rules.
fn resolve_reviews(
    context: Context<'_>,
    file: &TypeFile,
    templates: &BTreeMap<String, Register>,
) -> Result<BTreeMap<String, ReviewAnnotation>, Error> {
    let type_name = &file.header.name;
    let review = &file.review;
    if let Some(sources) = &review.sources {
        context.sources(type_name, sources)?;
    }
    if let Some(sources) = review
        .opaque
        .as_ref()
        .and_then(|opaque| opaque.sources.as_ref())
    {
        context.sources(&format!("{type_name}.review.opaque"), sources)?;
    }
    for (key, annotation) in &review.entity {
        if let Some(sources) = &annotation.sources {
            context.sources(&format!("{type_name}.{key}"), sources)?;
        }
    }
    let entities = review_entities(context, file, templates)?;
    if let Some(key) = review
        .entity
        .keys()
        .find(|key| !entities.iter().any(|entity| entity.key == **key))
    {
        return Err(context.error(format!("{type_name}.{key}"), ErrorKind::ReviewUnknownEntity));
    }
    let mut resolved = BTreeMap::new();
    for entity in entities {
        let path = format!("{type_name}.{}", entity.key);
        let fail = |kind| context.error(&path, kind);
        let default = if entity.opaque {
            let opaque = review.opaque.clone().unwrap_or_default();
            ReviewOverride {
                sources: opaque.sources,
                provenance: opaque.provenance,
                accuracy: opaque.accuracy,
                completeness: opaque.completeness,
                naming: Some(NameOrigin::Opaque),
            }
        } else {
            ReviewOverride {
                sources: review.sources.clone(),
                provenance: review.provenance,
                accuracy: review.accuracy,
                completeness: review.completeness,
                naming: review.naming,
            }
        };
        let merged = match review.entity.get(&entity.key) {
            None => default,
            Some(stated) => merge(default, stated).map_err(fail)?,
        };
        let annotation = ReviewAnnotation {
            entity: path.clone(),
            sources: merged
                .sources
                .ok_or_else(|| fail(ErrorKind::ReviewIncomplete("sources")))?,
            provenance: Some(
                merged
                    .provenance
                    .ok_or_else(|| fail(ErrorKind::ReviewIncomplete("provenance")))?,
            ),
            accuracy: Some(
                merged
                    .accuracy
                    .ok_or_else(|| fail(ErrorKind::ReviewIncomplete("accuracy")))?,
            ),
            completeness: Some(
                merged
                    .completeness
                    .ok_or_else(|| fail(ErrorKind::ReviewIncomplete("completeness")))?,
            ),
            naming: Some(
                merged
                    .naming
                    .ok_or_else(|| fail(ErrorKind::ReviewIncomplete("naming")))?,
            ),
        };
        context.sources(&path, &annotation.sources)?;
        if !review_annotation_is_assertion(&annotation) {
            return Err(fail(ErrorKind::ReviewHint));
        }
        validate_naming(&path, Some(&annotation), &entity.position)
            .map_err(|error| fail(ErrorKind::Naming(error)))?;
        resolved.insert(entity.key, annotation);
    }
    Ok(resolved)
}

/// `default` with the keys `stated` sets, each of which must differ.
fn merge(default: ReviewOverride, stated: &ReviewOverride) -> Result<ReviewOverride, ErrorKind> {
    fn pick<T: Clone + PartialEq>(
        key: &'static str,
        default: Option<T>,
        stated: &Option<T>,
    ) -> Result<Option<T>, ErrorKind> {
        match stated {
            None => Ok(default),
            Some(value) if default.as_ref() == Some(value) => {
                Err(ErrorKind::ReviewRepeatsDefault(key))
            }
            Some(value) => Ok(Some(value.clone())),
        }
    }
    Ok(ReviewOverride {
        sources: pick("sources", default.sources, &stated.sources)?,
        provenance: pick("provenance", default.provenance, &stated.provenance)?,
        accuracy: pick("accuracy", default.accuracy, &stated.accuracy)?,
        completeness: pick("completeness", default.completeness, &stated.completeness)?,
        naming: pick("naming", default.naming, &stated.naming)?,
    })
}
