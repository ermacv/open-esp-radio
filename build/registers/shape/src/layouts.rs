//! Memory layouts: structures in RAM whose format the hardware defines and
//! which the CPU and the hardware hand to each other
//! (`soc/<vendor>/<soc>/registers/layouts/<name>.toml`, see
//! `docs/hardware-memory.md`).
//!
//! A layout has no address. An owner places it in a RAM region of the memory
//! map that its `placement` names. A layout is either a sequence of 32-bit
//! words the hardware may touch while the CPU holds a reference (`access =
//! "shared"`, volatile cells) or byte ranges the CPU reads only after a
//! handover (`access = "owned"`, a decoder over a fixed-size array). The
//! generated PAC carries no protocol: no ordering, fences or ownership.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use oer_build_registers_evidence::NameOrigin;
use oer_os_files::FileSystem;
use serde::Deserialize;

use crate::{
    Error,
    bits::{ones, storage},
    mmio::{self, BlockType, DMA_REGION, Field, FieldClass, render::Carried},
    names::{self, layout as camel},
    review::{
        OPAQUE_SUFFIX, Position, ReviewAnnotation, opaque_position_name,
        review_annotation_is_assertion, validate_naming,
    },
};

mod byte_array;
mod review;
mod review_defaults;
use review::LayoutReviewDefaults;
pub use review_defaults::ReviewMetadata;

type Result<T> = std::result::Result<T, Error>;

/// The largest layout the generator accepts, in bytes.
const MAX_LAYOUT_SIZE: u32 = 4096;

/// The schema of a layout file.
const LAYOUT_SCHEMA: u32 = 1;

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct LayoutFile {
    schema: u32,
    layout: LayoutSource,
    #[serde(default)]
    review: Vec<ReviewAnnotation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct LayoutSource {
    name: String,
    description: String,
    size: u32,
    align: u32,
    #[serde(default)]
    placement: Vec<String>,
    /// A layout whose geometry this one repeats: the same size, alignment,
    /// placement, words or ranges, and bits for every field both name.
    #[serde(default)]
    same_geometry_as: Option<String>,
    #[serde(default)]
    words: Vec<UnitSource>,
    #[serde(default)]
    bytes: Vec<UnitSource>,
    #[serde(default)]
    array: Option<LayoutArray>,
    #[serde(default)]
    review: Option<LayoutReviewDefaults>,
    /// What carries the fields: memory (the default) or a number the CPU
    /// computes.
    #[serde(default)]
    carrier: LayoutCarrier,
}

/// What a layout's fields lie in.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutCarrier {
    /// Memory: a structure in RAM whose format the hardware defines.
    #[default]
    Memory,
    /// A number the CPU computes, packed into named parts: no memory that
    /// the hardware reads or writes, so no image and no word. The PAC gives
    /// the number's split alone.
    CpuNumber,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct UnitSource {
    name: String,
    offset: u32,
    /// Bytes of a `[[layout.bytes]]` range; a word is always four.
    #[serde(default)]
    size: Option<u32>,
    access: LayoutAccess,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    opaque: bool,
    fields: Vec<FieldSource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct FieldSource {
    name: String,
    bits: String,
    writer: LayoutWriter,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    opaque: bool,
    #[serde(default)]
    placement: Vec<String>,
    #[serde(default)]
    points_to: Option<String>,
    #[serde(default)]
    encoding: Option<PointerEncoding>,
    #[serde(default)]
    phases: Vec<LayoutPhase>,
    #[serde(default)]
    values: Vec<LayoutValue>,
}

/// A named hardware image of a memory-layout field. Its field review supplies the sources.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LayoutValue {
    pub name: String,
    pub value: u32,
    #[serde(default)]
    pub description: Option<String>,
}

/// A fixed-size array of a shared-word or owned-byte layout.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LayoutArray {
    pub element: String,
    pub count: u32,
}

/// The controller's representation of a pointer field.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PointerEncoding {
    /// Nonzero 20-bit word index, reconstructed with the 0x2f SRAM prefix.
    BleCompressed,
}

/// One named handover phase and its sole writer.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LayoutPhase {
    pub name: String,
    pub writer: LayoutWriter,
}

/// How the CPU reaches a word or byte range.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutAccess {
    /// The hardware may touch it while the CPU holds the structure: volatile
    /// word access only.
    Shared,
    /// The CPU reads it only after a proven handover: plain bytes.
    Owned,
}

/// Who writes a field during the structure's use.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutWriter {
    Cpu,
    Hardware,
    Phased,
}

impl LayoutWriter {
    fn label(self) -> &'static str {
        match self {
            Self::Cpu => "the CPU",
            Self::Hardware => "the hardware",
            Self::Phased => "the participants in the declared phases",
        }
    }
}

/// Whether a layout is made of shared words or owned byte ranges.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutKind {
    Words,
    Bytes,
    /// A fixed array of shared-word layouts.
    Array,
    /// A borrowed decoder/writer over a fixed array of owned-byte layouts.
    ByteArray,
}

/// One validated memory layout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryLayout {
    pub name: String,
    pub description: String,
    pub size: u32,
    pub align: u32,
    /// RAM regions of the memory map the structure must lie in.
    pub placement: Vec<String>,
    /// The layout whose geometry this one repeats.
    pub same_geometry_as: Option<String>,
    pub kind: LayoutKind,
    pub array: Option<LayoutArray>,
    /// Words or byte ranges, in offset order.
    pub units: Vec<LayoutUnit>,
    pub review: Vec<ReviewAnnotation>,
    /// What carries the fields.
    pub carrier: LayoutCarrier,
}

/// A word or a byte range of a layout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LayoutUnit {
    pub name: String,
    pub offset: u32,
    /// Bytes: four for a word, one, two or four for a byte range.
    pub size: u32,
    pub access: LayoutAccess,
    pub description: Option<String>,
    /// Fields in bit order.
    pub fields: Vec<LayoutField>,
}

/// A bit field of a word or byte range, its bits counted in the unit's
/// little-endian value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LayoutField {
    pub values: Vec<LayoutValue>,
    pub name: String,
    pub low: u32,
    pub width: u32,
    pub writer: LayoutWriter,
    pub phases: Vec<LayoutPhase>,
    pub description: Option<String>,
    /// RAM regions an address this field holds must lie in.
    pub placement: Vec<String>,
    /// The layout an address this field holds points at.
    pub points_to: Option<String>,
    pub encoding: Option<PointerEncoding>,
}

impl MemoryLayout {
    /// Whether a typed reference may point at this layout: a word layout
    /// placed in the DMA region only.
    pub fn is_dma_target(&self) -> bool {
        matches!(self.kind, LayoutKind::Words | LayoutKind::Array) && self.placement == [DMA_REGION]
    }
}

impl LayoutUnit {
    /// Its width in bits.
    const fn bits(&self) -> u32 {
        self.size.saturating_mul(8)
    }

    /// The offset just past its last byte.
    const fn end(&self) -> u32 {
        self.offset.saturating_add(self.size)
    }

    /// Whether the CPU writes any field of this range.
    pub fn is_cpu_written(&self) -> bool {
        self.fields.iter().any(LayoutField::is_cpu_written)
    }
}

impl LayoutField {
    fn is_cpu_written(&self) -> bool {
        self.writer == LayoutWriter::Cpu
            || self
                .phases
                .iter()
                .any(|phase| phase.writer == LayoutWriter::Cpu)
    }
    /// Whether this field holds an address: of a buffer or of a layout.
    pub fn is_address(&self) -> bool {
        !self.placement.is_empty() || self.points_to.is_some()
    }

    /// Whether it holds an index of a chip's memory in place of an address.
    pub fn is_word_index(&self) -> bool {
        self.encoding == Some(PointerEncoding::BleCompressed)
    }

    fn mask(&self) -> u64 {
        u64::from(ones(self.width))
            .checked_shl(self.low)
            .unwrap_or(0)
    }

    /// The field's highest bit.
    const fn high(&self) -> u32 {
        self.low.saturating_add(self.width).saturating_sub(1)
    }
}

fn invalid(path: &Path, reason: impl std::fmt::Display) -> Error {
    Error::new(&path.display().to_string(), reason)
}

/// Parse files and check local geometry. The caller assigns placement before
/// validating relationships between layouts with `validate_layout_set`.
pub fn parse_layouts(
    fs: &dyn FileSystem,
    base: &Path,
    relative: &[String],
) -> Result<Vec<MemoryLayout>> {
    let mut seen = BTreeSet::new();
    let mut layouts = Vec::with_capacity(relative.len());
    for path in relative {
        if !seen.insert(path) {
            return Err(Error::new(
                "layouts",
                format!("duplicate layout file {path:?}"),
            ));
        }
        let path = base.join(path);
        let input = crate::read_text(fs, &path).map_err(|error| invalid(&path, error))?;
        let file: LayoutFile =
            toml_edit::de::from_str(&input).map_err(|error| invalid(&path, error))?;
        layouts.push(parse_layout(&path, file)?);
    }
    let kinds: BTreeMap<_, _> = layouts
        .iter()
        .map(|layout| (layout.name.clone(), layout.kind))
        .collect();
    for layout in &mut layouts {
        if let Some(array) = &layout.array
            && kinds.get(&array.element) == Some(&LayoutKind::Bytes)
        {
            layout.kind = LayoutKind::ByteArray;
        }
    }
    Ok(layouts)
}

/// Parse and validate one layout file on its own.
fn parse_layout(path: &Path, file: LayoutFile) -> Result<MemoryLayout> {
    if file.schema != LAYOUT_SCHEMA {
        return Err(invalid(path, format!("requires schema = {LAYOUT_SCHEMA}")));
    }
    let source = file.layout;
    let mut review_entities = BTreeMap::from([(source.name.clone(), false)]);
    for unit in source.words.iter().chain(&source.bytes) {
        let entity = format!("{}.{}", source.name, unit.name);
        review_entities.insert(entity.clone(), unit.opaque);
        for field in &unit.fields {
            review_entities.insert(format!("{entity}.{}", field.name), field.opaque);
        }
    }
    let resolved_review = review_defaults::resolve(
        file.review,
        &review_entities,
        |_, opaque| {
            source
                .review
                .as_ref()
                .map(|defaults| defaults.metadata(opaque))
        },
        "layout",
    )
    .map_err(|error| invalid(path, error))?;
    validate_name(&source.name).map_err(|reason| invalid(path, reason))?;
    if source.description.trim().is_empty() {
        return Err(invalid(path, "a layout needs a description"));
    }
    if !source.align.is_power_of_two() || source.align > 4096 {
        return Err(invalid(path, "align must be a power of two up to 4096"));
    }
    if source.size == 0
        || source.size > MAX_LAYOUT_SIZE
        || !source.size.is_multiple_of(source.align)
    {
        return Err(invalid(
            path,
            format!("size must be a nonzero multiple of align up to {MAX_LAYOUT_SIZE} bytes"),
        ));
    }
    validate_regions(&source.placement).map_err(|reason| invalid(path, reason))?;
    let (kind, sources) = match (
        source.words.is_empty(),
        source.bytes.is_empty(),
        &source.array,
    ) {
        (false, true, None) => (LayoutKind::Words, source.words),
        (true, false, None) => (LayoutKind::Bytes, source.bytes),
        (true, true, Some(array)) => {
            validate_name(&array.element).map_err(|reason| invalid(path, reason))?;
            if array.count == 0 {
                return Err(invalid(path, "an array needs a nonzero count"));
            }
            (LayoutKind::Array, Vec::new())
        }
        _ => {
            return Err(invalid(
                path,
                "a layout declares either [[layout.words]], [[layout.bytes]] or [layout.array]",
            ));
        }
    };
    if kind == LayoutKind::Words && source.align < 4 {
        return Err(invalid(
            path,
            "a word layout is aligned to at least 4 bytes",
        ));
    }
    let mut units = Vec::with_capacity(sources.len());
    let mut unit_names = BTreeSet::new();
    for unit in sources {
        let unit = parse_unit(kind, source.size, unit).map_err(|reason| invalid(path, reason))?;
        if !unit_names.insert(unit.name.clone()) {
            return Err(invalid(path, format!("duplicate unit {}", unit.name)));
        }
        units.push(unit);
    }
    units.sort_by_key(|unit| unit.offset);
    for pair in units.windows(2) {
        if let [left, right] = pair
            && left.end() > right.offset
        {
            return Err(invalid(
                path,
                format!("{} overlaps {}", left.name, right.name),
            ));
        }
    }
    if kind == LayoutKind::Words {
        // A shared structure is a sequence of cells: every word is declared,
        // an unknown one as `WORD_<offset>_OPAQUE`.
        for (offset, unit) in (0_u32..).step_by(4).zip(&units) {
            if unit.offset != offset {
                return Err(invalid(
                    path,
                    format!("word at offset {offset:#x} is not declared"),
                ));
            }
        }
        if units.last().map_or(0, LayoutUnit::end) != source.size {
            return Err(invalid(path, "the words do not cover the layout's size"));
        }
    }
    let layout = MemoryLayout {
        name: source.name,
        description: source.description,
        size: source.size,
        align: source.align,
        placement: source.placement,
        same_geometry_as: source.same_geometry_as,
        kind,
        array: source.array,
        units,
        review: resolved_review,
        carrier: source.carrier,
    };
    validate_reviews(&layout).map_err(|error| invalid(path, error))?;
    validate_carrier(&layout).map_err(|reason| invalid(path, reason))?;
    Ok(layout)
}

/// A number the CPU computes is one range of owned bytes the CPU alone
/// writes, placed nowhere and pointed at by nothing: the mark is refused on
/// anything the hardware reads or writes.
fn validate_carrier(layout: &MemoryLayout) -> core::result::Result<(), String> {
    if layout.carrier == LayoutCarrier::Memory {
        return Ok(());
    }
    let one_range = matches!(layout.units.as_slice(), [unit] if unit.size == layout.size);
    let hardware = !layout.placement.is_empty()
        || layout.same_geometry_as.is_some()
        || layout
            .units
            .iter()
            .flat_map(|unit| &unit.fields)
            .any(|field| {
                field.writer != LayoutWriter::Cpu
                    || !field.phases.is_empty()
                    || !field.placement.is_empty()
                    || field.points_to.is_some()
                    || field.encoding.is_some()
                    || !field.values.is_empty()
            });
    if layout.kind != LayoutKind::Bytes || !one_range || hardware {
        return Err(
            "carrier = \"cpu-number\" is one range of owned bytes the CPU alone writes, \
             placed nowhere: the hardware neither reads nor writes it"
                .to_owned(),
        );
    }
    Ok(())
}

fn parse_unit(kind: LayoutKind, layout_size: u32, source: UnitSource) -> Result<LayoutUnit> {
    validate_name(&source.name)?;
    if matches!(source.name.as_str(), "NEW" | "BYTES" | "ZEROED") {
        return Err(Error::new(
            "layouts",
            format!("unit name {} collides with a generated method", source.name),
        ));
    }
    let size = match (kind, source.size) {
        (LayoutKind::Words, None) => 4,
        (LayoutKind::Words, Some(_)) => {
            return Err(Error::new(
                "layouts",
                format!("word {} has no size; a word is four bytes", source.name),
            ));
        }
        (LayoutKind::Bytes, Some(size @ (1 | 2 | 4))) => size,
        (LayoutKind::Bytes, _) => {
            return Err(Error::new(
                "layouts",
                format!("byte range {} needs size 1, 2 or 4", source.name),
            ));
        }
        (LayoutKind::Array | LayoutKind::ByteArray, _) => {
            return Err(Error::new("layouts", "an array has no units"));
        }
    };
    let expected = match kind {
        LayoutKind::Words => LayoutAccess::Shared,
        LayoutKind::Bytes => LayoutAccess::Owned,
        LayoutKind::Array | LayoutKind::ByteArray => {
            return Err(Error::new("layouts", "an array has no units"));
        }
    };
    if source.access != expected {
        return Err(Error::new(
            "layouts",
            format!(
                "{} must be accessed {}: words are shared, byte ranges owned",
                source.name,
                match expected {
                    LayoutAccess::Shared => "shared",
                    LayoutAccess::Owned => "owned",
                }
            ),
        ));
    }
    if kind == LayoutKind::Words && !source.offset.is_multiple_of(4) {
        return Err(Error::new(
            "layouts",
            format!("word {} is not at a 4-byte offset", source.name),
        ));
    }
    if source
        .offset
        .checked_add(size)
        .is_none_or(|end| end > layout_size)
    {
        return Err(Error::new(
            "layouts",
            format!("{} lies outside the layout", source.name),
        ));
    }
    // A cited physical unit may have no declared bit capabilities. Keep its
    // exact image and geometry when the last unproved opaque field is removed.
    let mut fields = Vec::with_capacity(source.fields.len());
    let mut names = BTreeSet::new();
    let mut used = 0u64;
    for field in source.fields {
        let field = parse_field(kind, size, field)
            .map_err(|error| Error::new("layouts", format!("{}: {error}", source.name)))?;
        if !names.insert(field.name.clone()) {
            return Err(Error::new(
                "layouts",
                format!("{} declares field {} twice", source.name, field.name),
            ));
        }
        if used & field.mask() != 0 {
            return Err(Error::new(
                "layouts",
                format!("{}.{} overlaps another field", source.name, field.name),
            ));
        }
        used |= field.mask();
        fields.push(field);
    }
    fields.sort_by_key(|field| field.low);
    Ok(LayoutUnit {
        name: source.name,
        offset: source.offset,
        size,
        access: source.access,
        description: source.description,
        fields,
    })
}

fn parse_field(kind: LayoutKind, unit_size: u32, source: FieldSource) -> Result<LayoutField> {
    validate_name(&source.name)?;
    if matches!(source.name.as_str(), "BITS" | "FROM_BITS" | "ZERO")
        || source.name.starts_with("WITH_")
    {
        return Err(Error::new(
            "layouts",
            format!(
                "field name {} collides with a generated method",
                source.name
            ),
        ));
    }
    let (high, low) = parse_bits(&source.bits).ok_or_else(|| {
        Error::new(
            "layouts",
            format!("{}: bits must be \"N\" or \"HIGH:LOW\"", source.name),
        )
    })?;
    let unit_bits = unit_size.saturating_mul(8);
    if high < low || high >= unit_bits {
        return Err(Error::new(
            "layouts",
            format!(
                "{}: bits {} do not fit the {}-bit unit",
                source.name, source.bits, unit_bits
            ),
        ));
    }
    let width = high.saturating_sub(low).saturating_add(1);
    let mut value_names = BTreeSet::new();
    for value in &source.values {
        validate_name(&value.name)?;
        if !value_names.insert(&value.name) || u64::from(value.value) >= (1u64 << width) {
            return Err(Error::new(
                "layouts",
                "layout field values must have unique names and fit the field",
            ));
        }
    }
    if (!source.placement.is_empty() || source.points_to.is_some()) && !source.values.is_empty() {
        return Err(Error::new(
            "layouts",
            "a pointer field has no named integer values",
        ));
    }
    if source.encoding.is_some() && source.points_to.is_none() && source.placement.is_empty() {
        return Err(Error::new(
            "layouts",
            "encoding requires placement or points-to",
        ));
    }
    if !source.placement.is_empty() || source.points_to.is_some() {
        let expected_width = if source.encoding.is_some() { 20 } else { 32 };
        if kind != LayoutKind::Words || width != expected_width {
            return Err(Error::new(
                "layouts",
                format!(
                    "{}: only a whole-word address (or 20-bit ble-compressed pointer) of a word layout has a placement or points to a layout",
                    source.name
                ),
            ));
        }
        if !source.placement.is_empty() && source.points_to.is_some() {
            return Err(Error::new(
                "layouts",
                format!(
                    "{}: an address of a layout takes that layout's placement",
                    source.name
                ),
            ));
        }
        if !source.placement.is_empty() && source.placement != [DMA_REGION] {
            return Err(Error::new(
                "layouts",
                format!(
                    "{}: a typed address lies in the {DMA_REGION} region only",
                    source.name
                ),
            ));
        }
    }
    validate_regions(&source.placement)?;
    if let Some(layout) = &source.points_to {
        validate_name(layout)?;
    }
    if source.writer == LayoutWriter::Phased {
        let mut names = BTreeSet::new();
        if source.phases.is_empty() {
            return Err(Error::new(
                "layouts",
                "a phased writer needs nonempty phases",
            ));
        }
        for phase in &source.phases {
            if phase.name.trim().is_empty() || !names.insert(&phase.name) {
                return Err(Error::new(
                    "layouts",
                    "phase names must be nonempty and unique",
                ));
            }
            if phase.writer == LayoutWriter::Phased {
                return Err(Error::new(
                    "layouts",
                    "a phase writer must be cpu or hardware",
                ));
            }
        }
    } else if !source.phases.is_empty() {
        return Err(Error::new(
            "layouts",
            "only a phased writer declares phases",
        ));
    } else {
        // One writer, and no phases.
    }
    Ok(LayoutField {
        values: source.values,
        name: source.name,
        low,
        width,
        writer: source.writer,
        phases: source.phases,
        description: source.description,
        placement: source.placement,
        points_to: source.points_to,
        encoding: source.encoding,
    })
}

fn parse_bits(bits: &str) -> Option<(u32, u32)> {
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u32>().ok())
            .flatten()
    };
    match bits.split_once(':') {
        Some((high, low)) => Some((number(high)?, number(low)?)),
        None => number(bits).map(|bit| (bit, bit)),
    }
}

fn validate_regions(regions: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for region in regions {
        if region.is_empty()
            || !region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !seen.insert(region)
        {
            return Err(Error::new(
                "layouts",
                format!("invalid or duplicate placement region {region:?}"),
            ));
        }
    }
    Ok(())
}

/// Rust keywords: a name whose method would be one is rejected.
const KEYWORDS: [&str; 52] = [
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen", "union",
];

/// A layout, unit or field name: `UPPER_SNAKE`, starting with a letter.
fn validate_name(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !name.contains("__")
        && !name.ends_with('_');
    if !valid {
        return Err(Error::new(
            "layouts",
            format!("{name:?} is not an UPPER_SNAKE name"),
        ));
    }
    if KEYWORDS.contains(&snake(name).as_str()) {
        return Err(Error::new("layouts", format!("{name:?} is a Rust keyword")));
    }
    Ok(())
}

/// Every layout a field links to exists and is a word layout, and no name
/// is declared twice.
pub fn validate_layout_set(layouts: &[MemoryLayout]) -> Result<()> {
    let numbers = layouts
        .iter()
        .filter(|layout| layout.carrier == LayoutCarrier::CpuNumber)
        .map(|layout| layout.name.as_str())
        .collect::<BTreeSet<_>>();
    for layout in layouts {
        let named = layout
            .array
            .iter()
            .map(|array| array.element.as_str())
            .chain(
                layout
                    .units
                    .iter()
                    .flat_map(|unit| &unit.fields)
                    .filter_map(|field| field.points_to.as_deref()),
            )
            .find(|name| numbers.contains(name));
        if let Some(name) = named {
            return Err(Error::new(
                "layouts",
                format!(
                    "{} names {name}, a number the CPU computes, which is no memory",
                    layout.name
                ),
            ));
        }
    }
    let mut names = BTreeMap::new();
    for layout in layouts {
        if names.insert(layout.name.as_str(), layout.kind).is_some() {
            return Err(Error::new(
                "layouts",
                format!("duplicate memory layout {}", layout.name),
            ));
        }
    }
    for layout in layouts {
        if let Some(array) = &layout.array {
            let element = layouts
                .iter()
                .find(|candidate| {
                    candidate.name == array.element
                        && matches!(candidate.kind, LayoutKind::Words | LayoutKind::Bytes)
                })
                .ok_or_else(|| {
                    Error::new(
                        "layouts",
                        format!(
                            "{} array element {} is not a word or byte layout",
                            layout.name, array.element
                        ),
                    )
                })?;
            if element.size.checked_mul(array.count) != Some(layout.size)
                || element.align != layout.align
                || element.placement != layout.placement
            {
                return Err(Error::new(
                    "layouts",
                    format!(
                        "{} array size, alignment or placement differs from its elements",
                        layout.name
                    ),
                ));
            }
        }
        if let Some(other) = &layout.same_geometry_as {
            let other = layouts
                .iter()
                .find(|candidate| &candidate.name == other && candidate.name != layout.name)
                .ok_or_else(|| {
                    Error::new("layouts", format!(
                        "{} repeats the geometry of {other}, which is not another layout of this model",
                        layout.name
                    ))
                })?;
            validate_same_geometry(layout, other)?;
        }
        for unit in &layout.units {
            for field in &unit.fields {
                let Some(target) = &field.points_to else {
                    continue;
                };
                let target_layout = layouts.iter().find(|candidate| {
                    &candidate.name == target
                        && matches!(candidate.kind, LayoutKind::Words | LayoutKind::Array)
                });
                match target_layout {
                    None => {
                        return Err(Error::new(
                            "layouts",
                            format!(
                                "{}.{}.{} points to {target}, which is not a word layout of this model",
                                layout.name, unit.name, field.name
                            ),
                        ));
                    }
                    Some(target_layout) if !target_layout.is_dma_target() => {
                        return Err(Error::new(
                            "layouts",
                            format!(
                                "{}.{}.{} points to {target}, which is not placed in the {DMA_REGION} region only",
                                layout.name, unit.name, field.name
                            ),
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
    }
    Ok(())
}

/// `layout` repeats `other`'s geometry: kind, size, alignment, placement,
/// the words or ranges, and the bits of every field both units name.
fn validate_same_geometry(layout: &MemoryLayout, other: &MemoryLayout) -> Result<()> {
    let differs = |what: &str| {
        Error::new(
            "layouts",
            format!(
                "{} repeats the geometry of {} but its {what} differs",
                layout.name, other.name
            ),
        )
    };
    if layout.kind != other.kind || layout.size != other.size || layout.align != other.align {
        return Err(differs("size, alignment or kind"));
    }
    if layout.placement != other.placement {
        return Err(differs("placement"));
    }
    if layout.array != other.array {
        return Err(differs("array"));
    }
    if layout.units.len() != other.units.len() {
        return Err(differs("set of words"));
    }
    for (unit, peer) in layout.units.iter().zip(&other.units) {
        if unit.name != peer.name || unit.offset != peer.offset || unit.size != peer.size {
            return Err(differs(&format!("word {}", unit.name)));
        }
        for field in &unit.fields {
            if let Some(peer) = peer.fields.iter().find(|peer| peer.name == field.name)
                && (peer.low, peer.width) != (field.low, field.width)
            {
                return Err(differs(&format!("field {}.{}", unit.name, field.name)));
            }
        }
    }
    Ok(())
}

/// Reviews name entities of this layout; for publication the layout and
/// every unit and field carry a complete review, and every unit and field a
/// naming, by the same rules as registers and fields.
fn validate_reviews(layout: &MemoryLayout) -> Result<()> {
    let mut entities = BTreeMap::new();
    entities.insert(layout.name.clone(), None);
    for unit in &layout.units {
        let path = format!("{}.{}", layout.name, unit.name);
        let position = match layout.kind {
            LayoutKind::Words => opaque_position_name(
                Position::Register {
                    offset: unit.offset,
                },
                false,
            ),
            LayoutKind::Bytes => format!("BYTE_{:04X}{}", unit.offset, OPAQUE_SUFFIX),
            LayoutKind::Array | LayoutKind::ByteArray => {
                return Err(Error::new("layouts", "an array has no units"));
            }
        };
        entities.insert(path.clone(), Some(position));
        for field in &unit.fields {
            entities.insert(
                format!("{path}.{}", field.name),
                Some(opaque_position_name(
                    Position::Field {
                        offset: field.low,
                        width: field.width,
                    },
                    false,
                )),
            );
        }
    }
    let mut reviews = BTreeMap::new();
    for review in &layout.review {
        if !entities.contains_key(&review.entity) {
            return Err(Error::new(
                "layouts",
                format!(
                    "review entity {:?} does not exist in layout {}",
                    review.entity, layout.name
                ),
            ));
        }
        if reviews.insert(review.entity.as_str(), review).is_some() {
            return Err(Error::new(
                "layouts",
                format!("duplicate review entity {:?}", review.entity),
            ));
        }
        let mut sources = BTreeSet::new();
        if review
            .sources
            .iter()
            .any(|source| source.is_empty() || !sources.insert(source))
        {
            return Err(Error::new(
                "layouts",
                format!(
                    "review entity {:?} has empty or duplicate sources",
                    review.entity
                ),
            ));
        }
        let classification = [
            review.provenance.is_some(),
            review.accuracy.is_some(),
            review.completeness.is_some(),
        ]
        .into_iter()
        .filter(|stated| *stated)
        .count();
        if classification != 0 && classification != 3 {
            return Err(Error::new(
                "layouts",
                format!(
                    "review entity {:?} must define provenance, accuracy and completeness together",
                    review.entity
                ),
            ));
        }
    }
    for (entity, position) in &entities {
        let review = reviews.get(entity.as_str()).copied();
        match position {
            None => {
                if review.is_some_and(|review| review.naming.is_some()) {
                    validate_naming(entity, review, entity)
                        .map_err(|reason| Error::new("layouts", reason))?;
                }
            }
            Some(position) => validate_naming(entity, review, position)
                .map_err(|reason| Error::new("layouts", reason))?,
        }
        if !review.is_some_and(review_annotation_is_assertion) {
            return Err(Error::new(
                "layouts",
                format!(
                    "{entity} has no complete review: sources, provenance (not a hint), accuracy and completeness"
                ),
            ));
        }
    }
    Ok(())
}

/// Every range of `layouts` a field may carry, by `LAYOUT.UNIT`, each with
/// the bits its fields reach; `module` is the path of the module they render
/// as, seen from a register's.
pub fn carried(layouts: &[MemoryLayout], module: &'static str) -> BTreeMap<String, Carried> {
    layouts
        .iter()
        .flat_map(|layout| {
            // A word that names a memory is no plain value of a register.
            let plain = |range: &&LayoutUnit| !range.fields.iter().any(LayoutField::is_address);
            layout.units.iter().filter(plain).map(move |range| {
                let reach = range.fields.iter().fold(0_u32, |reach, field| {
                    reach | ones(field.width).checked_shl(field.low).unwrap_or(0)
                });
                (
                    format!("{}.{}", layout.name, range.name),
                    Carried {
                        stem: names::snake(&range.name),
                        ty: format!("{}{}", camel(&layout.name), camel(&range.name)),
                        module,
                        reach,
                        word: storage(range.size.saturating_mul(8)),
                    },
                )
            })
        })
        .collect()
}

/// Each field of `block` that carries ranges of `layouts`: a plain,
/// write-only or read-only field, each range named once and existing, and
/// each range's fields below the field's width.
///
/// # Errors
///
/// A field breaks one of these.
pub fn check_carries(
    block: &BlockType,
    layouts: &[MemoryLayout],
) -> std::result::Result<(), mmio::Error> {
    for (key, register) in &block.templates {
        for field in &register.fields {
            if !field.carries.is_empty() {
                check_field(field, layouts).map_err(|reason| {
                    let entity = format!("{}.{key}.{}", block.name(), field.name);
                    mmio::Error::new(&block.path, entity, mmio::ErrorKind::Carries(reason))
                })?;
            }
        }
    }
    Ok(())
}

/// The ranges of `layouts` one field carries.
fn check_field(field: &Field, layouts: &[MemoryLayout]) -> std::result::Result<(), String> {
    if !matches!(
        field.class,
        FieldClass::Plain | FieldClass::WriteOnly | FieldClass::ReadOnly
    ) || field.pointer.is_some()
        || field.family.is_some()
    {
        return Err(
            "only a plain, write-only or read-only field, not a pointer or an indexed one, carries a layout"
                .into(),
        );
    }
    let (_, width) = mmio::parse_bits(&field.bits).map_err(|reason| reason.to_string())?;
    let mut seen = BTreeSet::new();
    for carried in &field.carries {
        if !seen.insert(carried.as_str()) {
            return Err(format!("{carried} is carried twice"));
        }
        let Some((layout_name, unit_name)) = carried.split_once('.') else {
            return Err(format!("{carried} is not LAYOUT.RANGE"));
        };
        let unit = layouts
            .iter()
            .find(|layout| layout.name == layout_name)
            .and_then(|layout| layout.units.iter().find(|unit| unit.name == unit_name))
            .ok_or_else(|| format!("{carried} names no layout range"))?;
        let reach = unit
            .fields
            .iter()
            .map(|carried_field| carried_field.low.saturating_add(carried_field.width))
            .max()
            .unwrap_or(0);
        if reach > mmio::bits(width) {
            return Err(format!(
                "{carried} reaches bit {}, past the field's {} bits",
                reach.saturating_sub(1),
                mmio::bits(width)
            ));
        }
    }
    Ok(())
}

/// `UPPER_SNAKE` to `snake_case`.
fn snake(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// A region name as a constant: `dma-window` to `DMA_WINDOW`.
fn region_constant(region: &str) -> String {
    region.replace('-', "_").to_ascii_uppercase()
}

fn push_doc(output: &mut String, text: &str, indent: &str) {
    for line in text.trim().lines() {
        let line = line.trim();
        if line.is_empty() {
            crate::line(output, format_args!("{indent}///"));
        } else {
            crate::line(output, format_args!("{indent}/// {line}"));
        }
    }
}

fn mark_description(description: &mut Option<String>, naming: Option<&NameOrigin>) {
    let marker = match naming {
        Some(NameOrigin::Opaque) => "Opaque: meaning not established.",
        Some(NameOrigin::Descriptive) => "Project-assigned name.",
        Some(NameOrigin::Vendor) | None => return,
    };
    *description = Some(match description.take() {
        Some(text) if !text.trim().is_empty() => format!("{marker} {text}"),
        _ => marker.to_owned(),
    });
}

/// A unit or field's published description, with its name origin.
fn described(review: &[ReviewAnnotation], entity: &str, description: Option<&str>) -> String {
    let mut text = description.map(str::to_owned);
    let naming = review
        .iter()
        .find(|review| review.entity == entity)
        .and_then(|review| review.naming);
    mark_description(&mut text, naming.as_ref());
    text.unwrap_or_default()
}

fn sources_line(review: &[ReviewAnnotation], entity: &str) -> Option<String> {
    let review = review.iter().find(|review| review.entity == entity)?;
    (!review.sources.is_empty()).then(|| format!("SOURCE: {}.", review.sources.join(", ")))
}

/// Which memory an address in a layout lies in.
#[derive(Clone, Copy, Debug)]
pub enum Reach<'r> {
    /// A chip's: its RAM regions by name, each `start..end`.
    Chip(&'r BTreeMap<String, (u64, u64)>),
    /// Its instance's: what holds an address, and what is placed for one,
    /// names it by a parameter `M`.
    Instance,
}

/// How a type of the rendered module names the memory of its addresses.
#[derive(Clone, Copy)]
struct Memory {
    /// After the type's name in its definition.
    declared: &'static str,
    /// After `impl`.
    bound: &'static str,
    /// After the type's name where it is used.
    used: &'static str,
    /// The marker's value, after a tuple's word.
    marker: &'static str,
    /// The marker's type, after a tuple's word.
    marked: &'static str,
}

impl Memory {
    /// A type that names none.
    const NONE: Self = Self {
        declared: "",
        bound: "",
        used: "",
        marker: "",
        marked: "",
    };
    /// A type of its instance's memory.
    const INSTANCE: Self = Self {
        declared: "<M: oer_portable_memory_dma::DmaWindow>",
        bound: "<M: oer_portable_memory_dma::DmaWindow>",
        used: "<M>",
        marker: ", core::marker::PhantomData",
        marked: ", core::marker::PhantomData<fn() -> M>",
    };

    const fn of(named: bool) -> Self {
        if named { Self::INSTANCE } else { Self::NONE }
    }

    const fn is_named(self) -> bool {
        !self.used.is_empty()
    }
}

impl Reach<'_> {
    /// How the type of `layout` itself names its memory: a layout placed for
    /// an address does.
    fn of_layout(self, layout: &MemoryLayout) -> Memory {
        Memory::of(matches!(self, Self::Instance) && layout.is_dma_target())
    }

    /// How the types of `unit`'s word name it: a word that holds an address
    /// does.
    fn of_word(self, unit: &LayoutUnit) -> Memory {
        Memory::of(
            matches!(self, Self::Instance) && unit.fields.iter().any(LayoutField::is_address),
        )
    }
}

/// The types of a unit's `layouts` that name its instance's memory: a chip's
/// PAC gives each its own.
pub fn of_an_instance(layouts: &[MemoryLayout]) -> Vec<String> {
    let mut types = Vec::new();
    for layout in layouts {
        let ty = camel(&layout.name);
        if Reach::Instance.of_layout(layout).is_named() {
            types.push(ty.clone());
        }
        for unit in &layout.units {
            if Reach::Instance.of_word(unit).is_named() {
                let value = format!("{ty}{}", camel(&unit.name));
                types.push(format!("{value}Cell"));
                types.push(value);
            }
        }
    }
    types
}

/// Render the layouts as one `layouts` module of the PAC API: the RAM
/// regions they name, a type per layout, a cell and a value per shared word,
/// a value per owned byte range; `reach` says whose memory their addresses
/// are in.
pub fn render(layouts: &[MemoryLayout], reach: Reach<'_>) -> Result<String> {
    let mut output = String::new();
    let none = BTreeMap::new();
    let regions = match reach {
        Reach::Chip(regions) => regions,
        Reach::Instance => &none,
    };
    let dma_region = regions.contains_key(DMA_REGION);
    if layouts.is_empty() && !dma_region {
        return Ok(output);
    }
    output.push_str(
        "/// Memory layouts: structures in RAM whose format the hardware defines,\n\
         /// generated from the register model's `layouts/`. They carry no protocol:\n\
         /// no ordering, fences or ownership.\n\
         pub mod layouts {\n",
    );
    let mut named = BTreeSet::new();
    // An instance's memory has no name here.
    for layout in layouts.iter().filter(|_| matches!(reach, Reach::Chip(_))) {
        named.extend(layout.placement.iter().map(String::as_str));
        for unit in &layout.units {
            for field in &unit.fields {
                named.extend(field.placement.iter().map(String::as_str));
            }
        }
    }
    if dma_region {
        named.insert(DMA_REGION);
    }
    for region in named {
        let (start, end) = regions.get(region).ok_or_else(|| {
            Error::new(
                "layouts",
                format!("placement region {region} is not a RAM region"),
            )
        })?;
        if *end > 1 << 32 {
            return Err(Error::new(
                "layouts",
                format!("placement region {region} does not fit a 32-bit address"),
            ));
        }
        crate::line(
            &mut output,
            format_args!(
                "/// The `{region}` RAM region of the memory map.\n\
             pub const {}: core::ops::Range<u32> = 0x{start:08x}..0x{end:08x};\n",
                region_constant(region)
            ),
        );
    }
    let addressed = layouts
        .iter()
        .flat_map(|layout| &layout.units)
        .flat_map(|unit| &unit.fields)
        .any(LayoutField::is_address);
    if matches!(reach, Reach::Chip(_)) && (addressed || dma_region) {
        render_addresses(&mut output, layouts, regions)?;
    }
    for layout in layouts {
        let memory = reach.of_layout(layout);
        if memory.is_named() {
            crate::line(
                &mut output,
                format_args!(
                    "impl{} oer_portable_memory_dma::DmaLayout for {}{} {{\ntype Window = M;\n}}\n",
                    memory.bound,
                    camel(&layout.name),
                    memory.used,
                ),
            );
        }
    }
    for layout in layouts {
        if layout.carrier == LayoutCarrier::CpuNumber {
            render_number(&mut output, layout);
            continue;
        }
        match layout.kind {
            LayoutKind::Words => render_words(&mut output, layout, reach),
            LayoutKind::Bytes => render_bytes(&mut output, layout),
            LayoutKind::Array => render_array(&mut output, layout, reach),
            LayoutKind::ByteArray => {
                let element = layout
                    .array
                    .as_ref()
                    .and_then(|array| layouts.iter().find(|entry| entry.name == array.element))
                    .ok_or_else(|| {
                        Error::new("layouts", "a byte array needs its element layout")
                    })?;
                byte_array::render(&mut output, layout, element);
            }
        }
    }
    output.push_str("}\n");
    Ok(output)
}

/// The typed addresses of the DMA region: a buffer address and a reference
/// to a layout placed there, `oer-portable-memory-dma`'s types bound to this chip's
/// window. Their constructors are `unsafe` in `oer-portable-memory-dma`: the caller
/// promises an address inside a static the HAL placed in the region.
fn render_addresses(
    output: &mut String,
    layouts: &[MemoryLayout],
    regions: &BTreeMap<String, (u64, u64)>,
) -> Result<()> {
    let region = region_constant(DMA_REGION);
    crate::line(
        output,
        format_args!(
            "/// The [`{region}`] region as `oer-portable-memory-dma`'s typed addresses name it.\n\
         pub struct DmaWindow;\n\n\
         impl oer_portable_memory_dma::DmaWindow for DmaWindow {{\n\
         const RANGE: core::ops::Range<u32> = {region};\n\
         }}\n\n\
         /// An address inside [`{region}`] whose memory stays reserved for the\n\
         /// hardware while it may read the address, as the hardware reads it.\n\
         pub type DmaWindowAddress = oer_portable_memory_dma::DmaWindowAddress<DmaWindow>;\n\n\
         /// The address of a layout inside [`{region}`].\n\
         pub use oer_portable_memory_dma::DmaRef;\n\n\
         /// A layout placed in [`{region}`] only, which a [`DmaRef`] may point at.\n\
         pub trait DmaLayout: oer_portable_memory_dma::DmaLayout<Window = DmaWindow> {{}}\n\n\
         impl<L: oer_portable_memory_dma::DmaLayout<Window = DmaWindow>> DmaLayout for L {{}}\n"
        ),
    );
    for layout in layouts.iter().filter(|layout| layout.is_dma_target()) {
        let ty = camel(&layout.name);
        crate::line(
            output,
            format_args!(
                "impl oer_portable_memory_dma::DmaLayout for {ty} {{\ntype Window = DmaWindow;\n}}\n"
            ),
        );
    }
    if let Some(prefix) = ble_prefix(layouts, regions)? {
        crate::line(
            output,
            format_args!(
                "/// The address bits above a BLE word index: the start of the region\n\
            /// the layouts that hold BLE pointers are placed in.\n\
            pub const BLE_POINTER_PREFIX: u32 = 0x{prefix:08x};\n\n\
            /// The nonzero BLE word index of `address`, if it is encodable.\n\
            pub const fn ble_word_index(address: u32) -> Option<u32> {{\n\
            let index = oer_portable_values_bounded::bits::U32::<20>::field::<2>(address).get();\n\
            let window = oer_portable_values_bounded::bits::U32::<20>::ZERO.place::<2>(address);\n\
            let lanes = oer_portable_values_bounded::bits::U32::<2>::ZERO.place::<0>(window);\n\
            if lanes != BLE_POINTER_PREFIX || oer_portable_values_bounded::bits::U32::<2>::field::<0>(address).get() != 0 || index == 0 {{ None }} else {{ Some(index) }}\n\
            }}"
            ),
        );
    }
    Ok(())
}

/// The bytes a BLE word index reaches: 20 bits of 4-byte words.
const BLE_REACH: u64 = 1 << (20 + 2);

/// The prefix of the BLE compressed pointers: the start of the one region
/// the layouts holding such a pointer are placed in. A region that does not
/// start on the index's reach, or is longer than it, holds addresses no
/// index names.
fn ble_prefix(
    layouts: &[MemoryLayout],
    regions: &BTreeMap<String, (u64, u64)>,
) -> Result<Option<u64>> {
    let mut placed = BTreeSet::new();
    for layout in layouts {
        let holds = layout
            .units
            .iter()
            .flat_map(|unit| &unit.fields)
            .any(|field| field.encoding == Some(PointerEncoding::BleCompressed));
        if holds {
            if layout.placement.is_empty() {
                return Err(Error::new(
                    "layouts",
                    format!(
                        "{}: a layout with a ble-compressed pointer has a placement",
                        layout.name
                    ),
                ));
            }
            placed.extend(layout.placement.iter().map(String::as_str));
        }
    }
    let mut placed = placed.into_iter();
    let Some(region) = placed.next() else {
        return Ok(None);
    };
    if let Some(other) = placed.next() {
        return Err(Error::new(
            "layouts",
            format!(
                "ble-compressed pointers lie in {region} and {other}: one prefix names one region"
            ),
        ));
    }
    let (start, end) = regions.get(region).ok_or_else(|| {
        Error::new(
            "layouts",
            format!("placement region {region} is not a RAM region"),
        )
    })?;
    if start % BLE_REACH != 0 || end.saturating_sub(*start) > BLE_REACH {
        return Err(Error::new(
            "layouts",
            format!(
                "placement region {region} ({start:#x}..{end:#x}) is not inside one {BLE_REACH:#x}-byte reach of a BLE word index"
            ),
        ));
    }
    Ok(Some(*start))
}

fn render_array(output: &mut String, layout: &MemoryLayout, reach: Reach<'_>) {
    let Some(array) = &layout.array else { return };
    let ty = camel(&layout.name);
    let element = camel(&array.element);
    let count = array.count;
    let memory = reach.of_layout(layout);
    let Memory {
        declared,
        bound,
        used,
        ..
    } = memory;
    // An array and its element lie in one memory: the loader checked it.
    let (zeroable, checked) = checked_as(memory);
    push_doc(output, &layout.description, "");
    if let Some(line) = sources_line(&layout.review, &layout.name) {
        crate::line(output, format_args!("/// {line}"));
    }
    crate::line(
        output,
        format_args!(
            "#[repr(C, align({}))]\n#[derive(bytemuck::Zeroable)]\n{zeroable}pub struct {ty}{declared} {{ entries: [{element}{used}; {count}] }}\n\
        const _: () = {{ {checked}if core::mem::size_of::<{ty}{any}>() != {} {{ panic!(\"the layout's size is the hardware's\") }}\n\
        if core::mem::align_of::<{ty}{any}>() != {} {{ panic!(\"the layout's alignment is the hardware's\") }} }};\n\
        impl{bound} {ty}{used} {{\n\
        pub const SIZE: usize = {};\n\
        pub const ALIGN: usize = {};\n\
        pub const PLACEMENT: &'static [core::ops::Range<u32>] = &[{}];\n\
        pub const fn zeroed() -> Self {{ Self {{ entries: [const {{ {element}::zeroed() }}; {count}] }} }}\n\
        pub fn entry(&self, index: usize) -> Option<&{element}{used}> {{ self.entries.get(index) }}\n\
        }}\n",
            layout.align,
            layout.size,
            layout.align,
            layout.size,
            layout.align,
            placement_list(&layout.placement, memory),
            any = if memory.is_named() { "<AnyMemory>" } else { "" },
        ),
    );
}

/// What a definition over `memory` adds: the bound its derive must not ask,
/// and a memory of no address to measure the type with.
const fn checked_as(memory: Memory) -> (&'static str, &'static str) {
    if memory.is_named() {
        (
            "#[zeroable(bound = \"\")]\n",
            "struct AnyMemory;\n\
             impl oer_portable_memory_dma::DmaWindow for AnyMemory {\n\
             const RANGE: core::ops::Range<u32> = 0..0;\n}\n",
        )
    } else {
        ("", "")
    }
}

fn placement_list(regions: &[String], memory: Memory) -> String {
    if memory.is_named() {
        return "M::RANGE".to_owned();
    }
    regions
        .iter()
        .map(|region| region_constant(region))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_words(output: &mut String, layout: &MemoryLayout, reach: Reach<'_>) {
    let ty = camel(&layout.name);
    let memory = reach.of_layout(layout);
    let Memory {
        declared,
        bound,
        used,
        ..
    } = memory;
    let (zeroable, checked) = checked_as(memory);
    let any = if memory.is_named() { "<AnyMemory>" } else { "" };
    push_doc(output, &layout.description, "");
    crate::line(
        output,
        format_args!(
            "///\n/// {} bytes, aligned to {}; its zero bytes are an all-zero structure.",
            layout.size, layout.align
        ),
    );
    if let Some(line) = sources_line(&layout.review, &layout.name) {
        crate::line(output, format_args!("/// {line}"));
    }
    crate::line(
        output,
        format_args!(
            "#[repr(C, align({}))]\n#[derive(bytemuck::Zeroable)]\n{zeroable}pub struct {ty}{declared} {{",
            layout.align
        ),
    );
    for unit in &layout.units {
        crate::line(
            output,
            format_args!(
                "    {}: {ty}{}Cell{},",
                snake(&unit.name),
                camel(&unit.name),
                reach.of_word(unit).used
            ),
        );
    }
    if memory.is_named() {
        output.push_str("    memory: core::marker::PhantomData<fn() -> M>,\n");
    }
    crate::line(
        output,
        format_args!(
            "}}\n\n\
         const _: () = {{\n\
         {checked}if core::mem::size_of::<{ty}{any}>() != {} {{ panic!(\"the layout's size is the hardware's\") }}\n\
         if core::mem::align_of::<{ty}{any}>() != {} {{ panic!(\"the layout's alignment is the hardware's\") }}\n\
         }};\n",
            layout.size, layout.align
        ),
    );
    crate::line(
        output,
        format_args!(
            "impl{bound} {ty}{used} {{\n\
         /// The structure's size in bytes.\n\
         pub const SIZE: usize = {};\n\
         /// The alignment the hardware requires, in bytes.\n\
         pub const ALIGN: usize = {};\n\
         /// The RAM regions the structure must lie in.\n\
         pub const PLACEMENT: &'static [core::ops::Range<u32>] = &[{}];\n\n\
         /// The all-zero structure.\n\
         pub const fn zeroed() -> Self {{\n\
         Self {{",
            layout.size,
            layout.align,
            placement_list(&layout.placement, memory)
        ),
    );
    for unit in &layout.units {
        crate::line(
            output,
            format_args!(
                "{}: {ty}{}Cell(oer_portable_memory_dma::VolatileCell::new(0){}),",
                snake(&unit.name),
                camel(&unit.name),
                reach.of_word(unit).marker
            ),
        );
    }
    if memory.is_named() {
        output.push_str("memory: core::marker::PhantomData,\n");
    }
    output.push_str("}\n}\n");
    for unit in &layout.units {
        let value = format!("{ty}{}", camel(&unit.name));
        crate::line(output, format_args!(""));
        push_doc(
            output,
            &format!("The `{}` word at offset {:#x}.", unit.name, unit.offset),
            "    ",
        );
        crate::line(
            output,
            format_args!(
                "    pub const fn {}(&self) -> &{value}Cell{} {{\n&self.{}\n}}",
                snake(&unit.name),
                reach.of_word(unit).used,
                snake(&unit.name)
            ),
        );
    }
    output.push_str("}\n\n");
    for unit in &layout.units {
        render_word(output, layout, unit, &ty, reach.of_word(unit));
    }
}

fn render_word(
    output: &mut String,
    layout: &MemoryLayout,
    unit: &LayoutUnit,
    ty: &str,
    memory: Memory,
) {
    let entity = format!("{}.{}", layout.name, unit.name);
    let value = format!("{ty}{}", camel(&unit.name));
    let Memory {
        declared,
        bound,
        used,
        marker,
        marked,
    } = memory;
    let (zeroable, _) = checked_as(memory);
    let description = described(&layout.review, &entity, unit.description.as_deref());
    crate::line(
        output,
        format_args!(
            "/// The `{}.{}` word as the hardware may change it: volatile access only.\n\
         #[repr(transparent)]\n\
         #[derive(bytemuck::Zeroable)]\n\
         {zeroable}pub struct {value}Cell{declared}(oer_portable_memory_dma::VolatileCell<u32>{marked});\n\n\
         impl{bound} {value}Cell{used} {{\n\
         /// One volatile read of the word.\n\
         #[inline]\n\
         pub fn read(&self) -> {value}{used} {{\n{value}(self.0.get(){marker})\n}}\n\n\
         /// One volatile write of the whole word.\n\
         #[inline]\n\
         pub fn write(&self, value: {value}{used}) {{\nself.0.set(value.0);\n}}\n\
         }}\n",
            layout.name, unit.name
        ),
    );
    if !description.is_empty() {
        push_doc(output, &description, "");
        output.push_str("///\n");
    }
    crate::line(
        output,
        format_args!("/// A value of the `{}.{}` word.", layout.name, unit.name),
    );
    if let Some(line) = sources_line(&layout.review, &entity) {
        crate::line(output, format_args!("/// {line}"));
    }
    crate::line(
        output,
        format_args!(
            "{}pub struct {value}{declared}(pub(crate) u32{marked});\n\n\
         impl{bound} {value}{used} {{\n\
         /// The all-zero word.\n\
         pub const ZERO: Self = Self(0{marker});\n",
            if memory.is_named() {
                ""
            } else {
                "#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]\n"
            }
        ),
    );
    if memory.is_named() {
        output.push_str(
            "const fn of(image: u32) -> Self { Self(image, core::marker::PhantomData) }\n",
        );
    }
    for field in &unit.fields {
        render_field(output, layout, unit, field, "u32", Some(memory));
    }
    output.push_str("}\n\n");
    if memory.is_named() {
        render_word_traits(output, &value, memory);
    }
    render_layout_word(output, &value, "u32", memory);
}

/// What a derive gives a word's value, for one that names a memory: a derive
/// would ask it of the memory too.
fn render_word_traits(output: &mut String, value: &str, memory: Memory) {
    let Memory { bound, used, .. } = memory;
    crate::line(
        output,
        format_args!(
            "impl{bound} Clone for {value}{used} {{ fn clone(&self) -> Self {{ *self }} }}\n\
         impl{bound} Copy for {value}{used} {{}}\n\
         impl{bound} core::fmt::Debug for {value}{used} {{\n\
         fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {{\n\
         formatter.debug_tuple(\"{value}\").field(&self.0).finish()\n}}\n}}\n\
         impl{bound} Default for {value}{used} {{ fn default() -> Self {{ Self::ZERO }} }}\n\
         impl{bound} Eq for {value}{used} {{}}\n\
         impl{bound} core::hash::Hash for {value}{used} {{\n\
         fn hash<H: core::hash::Hasher>(&self, state: &mut H) {{ core::hash::Hash::hash(&self.0, state); }}\n}}\n\
         impl{bound} PartialEq for {value}{used} {{ fn eq(&self, other: &Self) -> bool {{ self.0 == other.0 }} }}\n"
        ),
    );
}

fn render_field(
    output: &mut String,
    layout: &MemoryLayout,
    unit: &LayoutUnit,
    field: &LayoutField,
    unit_type: &str,
    written: Option<Memory>,
) {
    let builders = written.is_some();
    let memory = written.unwrap_or(Memory::NONE);
    // The value made of a new image: a word that names a memory has a maker.
    let of = if memory.is_named() {
        "Self::of"
    } else {
        "Self"
    };
    let entity = format!("{}.{}.{}", layout.name, unit.name, field.name);
    let name = snake(&field.name);
    let constant = &field.name;
    let field_type = if field.width == 1 {
        "bool"
    } else {
        storage(field.width)
    };
    let maximum = ones(field.width);
    crate::line(
        output,
        format_args!(
            "/// Width of `{constant}` in bits.\npub const {constant}_WIDTH: u32 = {};\n/// Greatest unsigned image of `{constant}`.\npub const {constant}_MAX: u32 = 0x{maximum:x};",
            field.width
        ),
    );
    for value in &field.values {
        if let Some(description) = &value.description {
            push_doc(output, description, "");
        }
        if let Some(line) = sources_line(&layout.review, &entity) {
            crate::line(output, format_args!("/// {line}"));
        }
        let image = if field.width == 1 {
            (value.value != 0).to_string()
        } else {
            value.value.to_string()
        };
        crate::line(
            output,
            format_args!(
                "/// Named image of `{constant}`.\npub const {constant}_{}: {field_type} = {image};",
                value.name
            ),
        );
    }
    let unit_bits = unit.bits();
    let bits = if field.width == 1 {
        format!("bit {}", field.low)
    } else {
        format!("bits {}:{}", field.high(), field.low)
    };
    let mut doc = described(&layout.review, &entity, field.description.as_deref());
    if !doc.is_empty() {
        doc.push('\n');
    }
    crate::text(
        &mut doc,
        format_args!(
            "\n`{}`, {bits}; written by {}.",
            field.name,
            field.writer.label()
        ),
    );
    for phase in &field.phases {
        crate::text(
            &mut doc,
            format_args!(" Phase `{}`: {}.", phase.name, phase.writer.label()),
        );
    }
    if !field.placement.is_empty() {
        crate::text(
            &mut doc,
            format_args!(
                " The address lies in {}.",
                if memory.is_named() {
                    "the instance's memory".to_owned()
                } else {
                    field
                        .placement
                        .iter()
                        .map(|region| format!("[`{}`]", region_constant(region)))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
        );
    }
    if let Some(target) = &field.points_to {
        crate::text(
            &mut doc,
            format_args!(" The address of a [`{}`], or zero.", camel(target)),
        );
    }
    if let Some(line) = sources_line(&layout.review, &entity) {
        crate::text(&mut doc, format_args!("\n{line}"));
    }
    push_doc(output, &doc, "    ");
    if field.width == 1 {
        // The bit is cut and placed by its geometry, in the number of the
        // unit's width.
        let bit = format!("oer_portable_values_bounded::bits::U{unit_bits}::<1>");
        let low = field.low;
        crate::line(
            output,
            format_args!(
                "    pub const fn {name}(self) -> bool {{ {bit}::field::<{low}>(self.0).get() != 0 }}\n"
            ),
        );
        if builders {
            // A one-bit field: the pair without an argument for a literal,
            // the value form for a value the caller holds.
            crate::line(
                output,
                format_args!(
                    "    /// This value with `{0}` set to one.\n\
                 pub const fn with_{name}(self) -> Self {{ {of}({bit}::constant::<1>().place::<{low}>(self.0)) }}\n\n\
                 /// This value with `{0}` cleared to zero.\n\
                 pub const fn without_{name}(self) -> Self {{ {of}({bit}::ZERO.place::<{low}>(self.0)) }}\n\n\
                 /// This value with `{0}` one if `value`, zero otherwise.\n\
                 pub const fn with_{name}_assigned(self, value: bool) -> Self {{\n\
                 let bit = if value {{ {bit}::constant::<1>() }} else {{ {bit}::ZERO }};\n\
                 {of}(bit.place::<{low}>(self.0))\n\
                 }}\n",
                    field.name
                ),
            );
        }
        return;
    }
    if field.is_address() {
        if field.encoding == Some(PointerEncoding::BleCompressed) {
            let low = field.low;
            let width = field.width;
            let number = format!("oer_portable_values_bounded::bits::U32::<{width}>");
            let read = format!("{number}::field::<{low}>(self.0).get()");
            let placed = format!("{number}::field::<0>(index).place::<{low}>(self.0)");
            crate::line(
                output,
                format_args!(
                    "    pub const fn {name}(self) -> u32 {{ {read} }}\n\
                /// The decoded address, without granting a reference to the memory.\n\
                pub const fn {name}_address(self) -> Option<u32> {{\n\
                let index = self.{name}();\n\
                if index == 0 {{ None }} else {{ Some(oer_portable_values_bounded::bits::U32::<20>::field::<0>(index).place::<2>(BLE_POINTER_PREFIX)) }}\n\
                }}\n"
                ),
            );
            if builders {
                let (parameter, index) = match &field.points_to {
                    Some(target) => (
                        format!("Option<DmaRef<{}>>", camel(target)),
                        "match value { None => 0, Some(reference) => match ble_word_index(reference.address().get()) { Some(index) => index, None => return None } }",
                    ),
                    None => (
                        "DmaWindowAddress".to_owned(),
                        "match ble_word_index(value.get()) { Some(index) => index, None => return None }",
                    ),
                };
                crate::line(
                    output,
                    format_args!(
                        "    /// Set a BLE pointer, preserving the other fields; reject an unencodable address.\n\
                    pub const fn with_{name}(self, value: {parameter}) -> Option<Self> {{\n\
                    let index = {index};\n\
                    Some({of}({placed}))\n\
                    }}\n\
                    /// Copy the encoded pointer from another word image, preserving every other bit.\n\
                    pub const fn with_{name}_from(self, image: Self) -> Self {{\n\
                    {of}({number}::field::<{low}>(image.0).place::<{low}>(self.0))\n\
                    }}\n"
                    ),
                );
                if field.points_to.is_none() {
                    crate::line(
                        output,
                        format_args!(
                            "    /// Clear the buffer pointer, preserving the other fields.\n\
                        pub const fn without_{name}(self) -> Self {{ {of}({number}::ZERO.place::<{low}>(self.0)) }}\n"
                        ),
                    );
                }
            }
            return;
        }
        crate::line(
            output,
            format_args!("    pub const fn {name}(self) -> u32 {{ self.0 }}\n"),
        );
        if !builders {
            return;
        }
        let used = memory.used;
        let home = if memory.is_named() {
            "oer_portable_memory_dma::"
        } else {
            ""
        };
        let (parameter, image) = match &field.points_to {
            Some(target) => (
                format!("Option<{home}DmaRef<{}{used}>>", camel(target)),
                "match value { Some(reference) => reference.address().get(), None => 0 }",
            ),
            None => (format!("{home}DmaWindowAddress{used}"), "value.get()"),
        };
        crate::line(
            output,
            format_args!(
                "    /// This value with `{}` set to `value`.\n\
             pub const fn with_{name}(self, value: {parameter}) -> Self {{ {of}({image}) }}\n",
                field.name
            ),
        );
        return;
    }
    let field_type = storage(field.width);
    let field_type_bits = match field_type {
        "u8" => 8,
        "u16" => 16,
        _ => 32,
    };
    // The field cut by its geometry, into its own raw type.
    let field_number = format!(
        "oer_portable_values_bounded::bits::U{field_type_bits}::<{}>",
        field.width
    );
    let unit_number = format!(
        "oer_portable_values_bounded::bits::U{unit_bits}::<{}>",
        field.width
    );
    let read = if field.low == 0 && field.width == unit_bits {
        "self.0".to_owned()
    } else if field_type == unit_type {
        format!("{field_number}::field::<{}>(self.0).get()", field.low)
    } else {
        format!(
            "{field_number}::field_{unit_type}::<{}>(self.0).get()",
            field.low
        )
    };
    crate::line(
        output,
        format_args!("    pub const fn {name}(self) -> {field_type} {{ {read} }}\n"),
    );
    if !builders {
        return;
    }
    let widened = if field_type == unit_type {
        "value".to_owned()
    } else {
        format!("value as {unit_type}")
    };
    // The value, which fits the field, placed by the field's geometry in the
    // unit, every other bit kept.
    let placed = format!(
        "{unit_number}::field::<0>({widened}).place::<{}>(self.0)",
        field.low
    );
    if field.width == field_type_bits {
        let combined = if field.width == unit_bits {
            format!("{of}(value)")
        } else {
            format!("{of}({placed})")
        };
        crate::line(
            output,
            format_args!(
                "    /// This value with `{}` set to `value`.\n\
             pub const fn with_{name}(self, value: {field_type}) -> Self {{ {combined} }}\n",
                field.name
            ),
        );
    } else {
        crate::line(
            output,
            format_args!(
                "    /// This value with `{}` set to `value`, a number of its {} bits.\n\
             pub const fn with_{name}(self, value: {field_number}) -> Self {{\n\
             let value = value.get();\n\
             {of}({placed})\n\
             }}\n",
                field.name, field.width
            ),
        );
        crate::line(
            output,
            format_args!(
                "    /// This value with `{}` set to `VALUE`, checked at compile time.\n\
             pub const fn with_{name}_constant<const VALUE: {field_type}>(self) -> Self {{\n\
             let value = {field_number}::constant::<VALUE>().get();\n\
             {of}({placed})\n\
             }}\n",
                field.name
            ),
        );
    }
}

fn render_bytes(output: &mut String, layout: &MemoryLayout) {
    let ty = camel(&layout.name);
    push_doc(output, &layout.description, "");
    crate::line(
        output,
        format_args!(
            "///\n/// A decoder over the {} bytes the hardware wrote, read only after the\n\
         /// handover that gives them to the CPU.",
            layout.size
        ),
    );
    if let Some(line) = sources_line(&layout.review, &layout.name) {
        crate::line(output, format_args!("/// {line}"));
    }
    crate::line(
        output,
        format_args!(
            "#[derive(Clone, Copy, Debug, Eq, PartialEq)]\n\
         pub struct {ty}<'a> {{\nbytes: &'a [u8; {size}],\n}}\n\n\
         impl<'a> {ty}<'a> {{\n\
         /// The structure's size in bytes.\n\
         pub const SIZE: usize = {size};\n\n\
         /// Decode the structure from its bytes.\n\
         pub const fn new(bytes: &'a [u8; {size}]) -> Self {{ Self {{ bytes }} }}\n\n\
         /// The bytes this decoder reads.\n\
         pub const fn bytes(self) -> &'a [u8; {size}] {{ self.bytes }}",
            size = layout.size
        ),
    );
    for unit in &layout.units {
        let value = format!("{ty}{}", camel(&unit.name));
        let unit_type = storage(unit.bits());
        let bytes = (unit.offset..unit.end())
            .map(|index| format!("self.bytes[{index}]"))
            .collect::<Vec<_>>()
            .join(", ");
        let range = if unit.size == 1 {
            format!("byte {:#x}", unit.offset)
        } else {
            format!("bytes {:#x}..{:#x}, little-endian", unit.offset, unit.end())
        };
        crate::line(
            output,
            format_args!(
                "\n    /// The `{}` range: {range}.\n\
             pub const fn {}(self) -> {value} {{ {value}({unit_type}::from_le_bytes([{bytes}])) }}",
                unit.name,
                snake(&unit.name)
            ),
        );
    }
    output.push_str("}\n\n");
    for unit in &layout.units {
        let entity = format!("{}.{}", layout.name, unit.name);
        let value = format!("{ty}{}", camel(&unit.name));
        let unit_type = storage(unit.bits());
        let description = described(&layout.review, &entity, unit.description.as_deref());
        if !description.is_empty() {
            push_doc(output, &description, "");
            output.push_str("///\n");
        }
        crate::line(
            output,
            format_args!("/// The `{}.{}` range.", layout.name, unit.name),
        );
        if let Some(line) = sources_line(&layout.review, &entity) {
            crate::line(output, format_args!("/// {line}"));
        }
        crate::line(
            output,
            format_args!(
                "#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\n\
             pub struct {value}(pub(crate) {unit_type});\n\n\
             impl {value} {{\n\
             /// The all-zero value, the word a range is built from.\n\
             pub const ZERO: Self = Self(0);\n"
            ),
        );
        for field in &unit.fields {
            render_field(
                output,
                layout,
                unit,
                field,
                unit_type,
                field.is_cpu_written().then_some(Memory::NONE),
            );
        }
        output.push_str("}\n\n");
        render_layout_word(output, &value, unit_type, Memory::NONE);
    }
    if layout.units.iter().any(LayoutUnit::is_cpu_written) {
        render_bytes_mut(output, layout);
    }
}

/// A number the CPU computes, as its parts: one structure of the parts, each
/// of its field's width, and the one function that splits the number. The
/// number is taken whole; bits outside every part are not stored.
fn render_number(output: &mut String, layout: &MemoryLayout) {
    let ty = camel(&layout.name);
    let Some(unit) = layout.units.first() else {
        return;
    };
    let number = storage(unit.bits());
    push_doc(output, &layout.description, "");
    crate::line(
        output,
        format_args!(
            "///\n/// The parts of a number the CPU computes, each of its field's width: no\n\
         /// memory, so no image and no word."
        ),
    );
    if let Some(line) = sources_line(&layout.review, &layout.name) {
        crate::line(output, format_args!("/// {line}"));
    }
    crate::line(
        output,
        format_args!("#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub struct {ty} {{"),
    );
    let part = |field: &LayoutField| {
        let bits = match field.width {
            1..=8 => (8, "U8"),
            9..=16 => (16, "U16"),
            _ => (32, "U32"),
        };
        (
            bits,
            format!(
                "oer_portable_values_bounded::bits::{}<{}>",
                bits.1, field.width
            ),
        )
    };
    let mut cuts = String::new();
    let mut widths = String::new();
    for field in &unit.fields {
        let entity = format!("{}.{}.{}", layout.name, unit.name, field.name);
        let description = described(&layout.review, &entity, field.description.as_deref());
        if !description.is_empty() {
            push_doc(output, &description, "");
            output.push_str("///\n");
        }
        crate::line(
            output,
            format_args!(
                "/// `{}`, bits {}:{} of the number.",
                field.name,
                field.high(),
                field.low
            ),
        );
        if let Some(line) = sources_line(&layout.review, &entity) {
            crate::line(output, format_args!("/// {line}"));
        }
        let ((part_bits, part_name), part_type) = part(field);
        crate::line(
            output,
            format_args!("pub {}: {part_type},", snake(&field.name)),
        );
        // The part cut out of the number by its geometry, into its own raw
        // type.
        let cut = if unit.bits() == part_bits {
            "field".to_owned()
        } else {
            format!("field_{}", storage(unit.bits()))
        };
        crate::line(
            &mut cuts,
            format_args!(
                "{}: oer_portable_values_bounded::bits::{part_name}::<{}>::{cut}::<{}>(number),",
                snake(&field.name),
                field.width,
                field.low
            ),
        );
        crate::line(
            &mut widths,
            format_args!(
                "/// Width of `{}` in bits.\npub const {}_WIDTH: u32 = {};",
                field.name, field.name, field.width
            ),
        );
    }
    crate::line(
        output,
        format_args!(
            "}}\n\nimpl {ty} {{\n{widths}\n\
         /// The parts of `number`, each cut at its field's bits; bits outside\n\
         /// every part are not stored.\n\
         #[inline]\npub const fn split(number: {number}) -> Self {{\nSelf {{\n{cuts}}}\n}}\n}}\n"
        ),
    );
}

/// An image's word, read through `oer_portable_machine_mmio::LayoutWord`: probes and
/// tests read it, the product does not (the root `clippy.toml` bans the
/// method).
fn render_layout_word(output: &mut String, value: &str, word: &str, memory: Memory) {
    let Memory { bound, used, .. } = memory;
    crate::line(
        output,
        format_args!(
            "impl{bound} oer_portable_machine_mmio::LayoutWord for {value}{used} {{\n\
         type Word = {word};\n\n\
         #[inline]\nfn word(self) -> {word} {{ self.0 }}\n}}\n"
        ),
    );
}

/// The CPU-side view of a byte layout with CPU-written fields: typed getters
/// for every range and typed setters for the ranges the CPU writes.
fn render_bytes_mut(output: &mut String, layout: &MemoryLayout) {
    let ty = camel(&layout.name);
    crate::line(
        output,
        format_args!(
            "/// A writer over the {size} bytes the CPU fills in: typed ranges, no raw\n\
         /// byte access outside this generated code.\n\
         #[derive(Debug, Eq, PartialEq)]\n\
         pub struct {ty}Mut<'a> {{\nbytes: &'a mut [u8; {size}],\n}}\n\n\
         impl<'a> {ty}Mut<'a> {{\n\
         /// Write through the structure's bytes.\n\
         pub const fn new(bytes: &'a mut [u8; {size}]) -> Self {{ Self {{ bytes }} }}\n\n\
         /// A read-only decoder over the bytes written so far.\n\
         pub const fn view(&self) -> {ty}<'_> {{ {ty}::new(self.bytes) }}",
            size = layout.size
        ),
    );
    for unit in layout.units.iter().filter(|unit| unit.is_cpu_written()) {
        let value = format!("{ty}{}", camel(&unit.name));
        let unit_type = storage(unit.bits());
        let name = snake(&unit.name);
        let stores = (0..unit.size)
            .map(|index| {
                format!(
                    "self.bytes[{}] = bytes[{index}];",
                    unit.offset.saturating_add(index)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        crate::line(
            output,
            format_args!(
                "\n    /// Store the `{}` range, little-endian.\n\
             pub fn set_{name}(&mut self, value: {value}) {{\n\
             let bytes = value.0.to_le_bytes();\n{stores}\n}}\n\n\
             /// The `{}` range as last stored.\n\
             pub const fn {name}(&self) -> {value} {{ self.view().{name}() }}",
                unit.name, unit.name
            ),
        );
        let _ = unit_type;
    }
    output.push_str("}\n\n");
}

#[cfg(test)]
mod tests;
