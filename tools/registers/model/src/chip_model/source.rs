//! The two file formats as written: a block type file and the chip root.

use std::collections::BTreeMap;

use oer_portable_bounded::{Index, Length};
use oer_tools_registers_contracts::{FactAccuracy, FactCompleteness, FactProvenance, NameOrigin};
use serde::Deserialize;

/// A width in bits as a file states it: refused past 32.
fn bit_width<'de, D: serde::Deserializer<'de>>(file: D) -> Result<Length<32>, D::Error> {
    let width = u32::deserialize(file)?;
    usize::try_from(width)
        .ok()
        .and_then(|width| Length::new(width).ok())
        .ok_or_else(|| serde::de::Error::custom(format!("a width of {width} bits is past 32")))
}

/// A register's width as a file states it, if it states one.
fn bit_width_option<'de, D: serde::Deserializer<'de>>(
    file: D,
) -> Result<Option<Length<32>>, D::Error> {
    bit_width(file).map(Some)
}

/// A bit of a 32-bit word as a file states it: refused past bit 31.
fn bit_index<'de, D: serde::Deserializer<'de>>(file: D) -> Result<Index<32>, D::Error> {
    let bit = u32::deserialize(file)?;
    usize::try_from(bit)
        .ok()
        .and_then(|bit| Index::new(bit).ok())
        .ok_or_else(|| serde::de::Error::custom(format!("bit {bit} is past bit 31")))
}

/// The schema of a block type file.
pub const TYPE_SCHEMA: u32 = 3;
/// The schema of a chip root file.
pub const ROOT_SCHEMA: u32 = 4;

/// One block type file: one hardware block, offsets from its base.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct TypeFile {
    pub schema: u32,
    #[serde(rename = "type")]
    pub header: TypeHeader,
    #[serde(default)]
    pub interrupt_outputs: Vec<InterruptOutput>,
    #[serde(default)]
    pub review: TypeReview,
    /// Sourced block geometry that is not encoded by a register field.
    #[serde(default)]
    pub geometry: Vec<Value>,
    #[serde(default)]
    pub registers: Vec<Register>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub commands: Vec<Command>,
    #[serde(default)]
    pub interrupt_pairs: Vec<InterruptPair>,
    #[serde(default)]
    pub doorbells: Vec<Doorbell>,
    /// Value lists that fields of one meaning share, by the sources' word.
    #[serde(default)]
    pub dictionaries: Vec<Dictionary>,
}

/// A value list several fields of the type refer to: one meaning, stated by
/// its sources, and one enum in the type's `dictionaries`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Dictionary {
    pub name: String,
    pub description: String,
    /// The width of every field that refers to it.
    #[serde(deserialize_with = "bit_width")]
    pub width: Length<32>,
    pub values: Vec<Value>,
    /// The sources that give its fields one meaning.
    pub sources: Vec<String>,
}

/// A chip's shared definitions (`definitions` of the root): the
/// dictionaries and flag sets that fields of several types name. A
/// definition lives in the narrowest place that holds all its fields: a
/// type's own file when they are all of one type.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Definitions {
    pub schema: u32,
    #[serde(default)]
    pub dictionaries: Vec<Dictionary>,
    #[serde(default)]
    pub flags: Vec<FlagSet>,
}

/// A set of named bits: a field whose value is any union of its flags.
/// `name` names the set, `flag` one of its members.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct FlagSet {
    pub name: String,
    pub flag: String,
    pub description: String,
    /// The width of every field that holds the set.
    #[serde(deserialize_with = "bit_width")]
    pub width: Length<32>,
    pub bits: Vec<Flag>,
    pub sources: Vec<String>,
}

/// One flag of a set: its bit in the field.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Flag {
    pub name: String,
    #[serde(deserialize_with = "bit_index")]
    pub bit: Index<32>,
    #[serde(default)]
    pub description: Option<String>,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct TypeHeader {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub space: Space,
    pub sources: Vec<String>,
}

/// The address space a type's registers live in.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Space {
    /// CPU memory-mapped registers of 8, 16 or 32 bits.
    #[default]
    Mmio,
    /// 8-bit registers addressed by index: an analog-I2C block's, reached
    /// by its code, or a device's, reached through a command port.
    ByteRegisters,
}

impl Space {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mmio => "mmio",
            Self::ByteRegisters => "byte-registers",
        }
    }

    pub(crate) const fn default_width(self) -> Length<32> {
        match self {
            Self::Mmio => Length::constant::<32>(),
            Self::ByteRegisters => Length::constant::<8>(),
        }
    }
}

/// A named interrupt output of a block; instances map it to sources.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct InterruptOutput {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub sources: Vec<String>,
}

/// The type's review: defaults and the overrides that differ from them.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct TypeReview {
    #[serde(default)]
    pub sources: Option<Vec<String>>,
    #[serde(default)]
    pub provenance: Option<FactProvenance>,
    #[serde(default)]
    pub accuracy: Option<FactAccuracy>,
    #[serde(default)]
    pub completeness: Option<FactCompleteness>,
    #[serde(default)]
    pub naming: Option<NameOrigin>,
    /// The default of every register and field named `*_OPAQUE`.
    #[serde(default)]
    pub opaque: Option<OpaqueReview>,
    /// Overrides keyed `REGISTER`, `REGISTER.FIELD`, `GROUP.REGISTER` or
    /// `GROUP.REGISTER.FIELD`.
    #[serde(default)]
    pub entity: BTreeMap<String, ReviewOverride>,
}

/// The review default of opaque entities; their naming is `opaque`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct OpaqueReview {
    #[serde(default)]
    pub sources: Option<Vec<String>>,
    #[serde(default)]
    pub provenance: Option<FactProvenance>,
    #[serde(default)]
    pub accuracy: Option<FactAccuracy>,
    #[serde(default)]
    pub completeness: Option<FactCompleteness>,
}

/// The keys of one entity's review that differ from its default.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ReviewOverride {
    #[serde(default)]
    pub sources: Option<Vec<String>>,
    #[serde(default)]
    pub provenance: Option<FactProvenance>,
    #[serde(default)]
    pub accuracy: Option<FactAccuracy>,
    #[serde(default)]
    pub completeness: Option<FactCompleteness>,
    #[serde(default)]
    pub naming: Option<NameOrigin>,
}

/// One register (or `dim` array of single words) of a type.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Register {
    pub name: String,
    /// From the block's base, or from the group's start.
    pub offset: u32,
    #[serde(default, deserialize_with = "bit_width_option")]
    pub width: Option<Length<32>>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub dim: Option<Dim>,
    #[serde(default)]
    pub reset: Option<Reset>,
    #[serde(default)]
    pub reserved: Option<Reserved>,
    #[serde(default)]
    pub fifo: Option<Sourced>,
    #[serde(default)]
    pub data_port: Option<Sourced>,
    #[serde(default)]
    pub read_side_effect: Option<Sourced>,
    #[serde(default)]
    pub read_safe: Option<ReadSafe>,
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub element_resets: Vec<Reset>,
    #[serde(default)]
    pub views: Vec<View>,
}

/// A repeated single word: `count` elements `stride` bytes apart.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Dim {
    #[serde(default)]
    pub first: u32,
    pub count: u32,
    pub stride: u32,
}

/// The reset value of the bits in `mask` (all bits when absent).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Reset {
    pub value: u32,
    #[serde(default)]
    pub mask: Option<u32>,
}

/// Bits a source marks reserved.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Reserved {
    pub mask: u32,
    pub sources: Vec<String>,
}

/// A register-level construct and its sources.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Sourced {
    pub sources: Vec<String>,
}

/// An analog byte whose read is qualified for a diagnostic capture.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ReadSafe {
    pub epoch: String,
    #[serde(default)]
    pub comparison_mask: Option<u32>,
    pub sources: Vec<String>,
}

/// One field: bits and one class.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Field {
    #[serde(default)]
    pub dim: Option<FieldDim>,
    #[serde(skip)]
    pub family: Option<FieldFamily>,
    pub name: String,
    /// `"n"` or `"high:low"`.
    pub bits: String,
    pub class: FieldClass,
    #[serde(default)]
    pub description: Option<String>,
    /// As written: a list, or a dictionary of the type.
    #[serde(default, rename = "values")]
    pub declared_values: DeclaredValues,
    /// The field's named values, the dictionary's when it refers to one.
    #[serde(skip)]
    pub values: Vec<Value>,
    /// The dictionary the values are, if they are one.
    #[serde(skip)]
    pub dictionary: Option<String>,
    /// The dictionary is the chip's, not the type's.
    #[serde(skip)]
    pub chip_dictionary: bool,
    /// The chip's flag set the field holds: `flags = "NAME"`.
    #[serde(default, rename = "flags")]
    pub declared_flags: Option<String>,
    /// The flag set, resolved.
    #[serde(skip)]
    pub flags: Option<FlagSet>,
    #[serde(default)]
    pub write_range: Option<WriteRange>,
    #[serde(default)]
    pub write_values_only: bool,
    /// Hardware value domain of the entire field (reads as well as writes).
    #[serde(default)]
    pub value_range: Option<ValueRange>,
    #[serde(default)]
    pub pointer: Option<Pointer>,
    /// Layout ranges (`LAYOUT.RANGE`) whose word the field's bits hold, least
    /// significant bit at the field's bit 0: each gets a typed setter and
    /// getter beside the field's own.
    #[serde(default)]
    pub carries: Vec<String>,
    /// The field is a window of a wider quantity, whose other bits the
    /// hardware does not take: the field gets a setter of the quantity.
    #[serde(default)]
    pub window: Option<Window>,
}

/// The quantity a field is a window of, as its sources state: its integer
/// type and the bit of it at the field's bit 0. The setter
/// `set_<field>_window` takes the quantity whole and writes its bits
/// `from..from + width`; the hardware takes no other bit of it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Window {
    pub quantity: Integer,
    #[serde(default)]
    pub from: u32,
    pub sources: Vec<String>,
}

/// An integer type a window's quantity or a vendor's number has.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Integer {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
}

impl Integer {
    /// Its width in bits.
    pub const fn width(self) -> u32 {
        match self {
            Self::U8 | Self::I8 => 8,
            Self::U16 | Self::I16 => 16,
            Self::U32 | Self::I32 => 32,
            Self::U64 => 64,
        }
    }

    /// Whether it is signed.
    pub const fn signed(self) -> bool {
        matches!(self, Self::I8 | Self::I16 | Self::I32)
    }

    /// Its Rust name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldDim {
    pub count: u32,
    pub stride: i32,
}
#[derive(Clone, Debug)]
pub struct FieldFamily {
    pub name: String,
    pub index: u32,
    pub count: u32,
    pub stride: i32,
}

/// What a read and a write of a field do: the closed set of classes the
/// ESP-IDF headers and the curated model state.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum FieldClass {
    /// `R/W`.
    Plain,
    /// `RO`, `R`, `HRO`, `RO/SS`.
    ReadOnly,
    /// Observation is established; arbitrary writes and replay are not.
    /// Only a separately sourced whole-word zero publication may write it.
    ReadObserved,
    /// `WO`.
    WriteOnly,
    /// `WT`: a write starts an action; reads back nothing.
    WriteTrigger,
    /// `WTC`, `W1C`: a one written clears it.
    WriteOneToClear,
    /// `W1S`, `WTS`, `WS`, `R/W1`: a one written sets it.
    SetOnly,
    /// `R/W/SC`, `R/W/WTC`: software sets it, the hardware clears it.
    SelfClearing,
    /// `R/W/SS`, ...: writable, and the hardware also writes it.
    HardwareWritten,
    /// `R_SS_RC`, "cleared by a read".
    ReadClears,
    /// "Do not use it in applications": never written.
    DebugOnly,
    /// No source states what a read or a write does: neither is generated.
    Unknown,
}

impl FieldClass {
    /// Whether a read has a defined value, independently of read side effects.
    pub fn readable(self) -> bool {
        !matches!(self, Self::WriteOnly | Self::WriteTrigger | Self::Unknown)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::ReadOnly => "read-only",
            Self::ReadObserved => "read-observed",
            Self::WriteOnly => "write-only",
            Self::WriteTrigger => "write-trigger",
            Self::WriteOneToClear => "write-one-to-clear",
            Self::SetOnly => "set-only",
            Self::SelfClearing => "self-clearing",
            Self::HardwareWritten => "hardware-written",
            Self::ReadClears => "read-clears",
            Self::DebugOnly => "debug-only",
            Self::Unknown => "unknown",
        }
    }

    /// Whether software writes a value of the field's own choosing.
    pub fn written(self) -> bool {
        !matches!(
            self,
            Self::ReadOnly
                | Self::ReadObserved
                | Self::ReadClears
                | Self::DebugOnly
                | Self::Unknown
        )
    }
}

/// A field's `values` as written.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum DeclaredValues {
    /// Its own list.
    List(Vec<Value>),
    /// A dictionary of the type: `values = { dictionary = "NAME" }`.
    Dictionary(DictionaryReference),
}

impl Default for DeclaredValues {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct DictionaryReference {
    pub dictionary: String,
}

/// A named value of a field.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Value {
    pub name: String,
    pub value: u32,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// A sourced bounded hardware domain, inclusive.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ValueRange {
    pub min: u32,
    pub max: u32,
    pub sources: Vec<String>,
}

/// A hardware pointer: a layout reference, or raw storage in a root region.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Pointer {
    #[serde(default)]
    pub points_to: Option<String>,
    pub placement: String,
    #[serde(default)]
    pub member_offset: u32,
    pub encoding: PointerEncoding,
    pub sources: Vec<String>,
}

/// The address image is `(address >> shift) & ((1 << width) - 1)`.
/// A compressed image uses its placement's base for the omitted high bits.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct PointerEncoding {
    #[serde(deserialize_with = "bit_width")]
    pub width: Length<32>,
    #[serde(deserialize_with = "bit_index")]
    pub shift: Index<32>,
    #[serde(default)]
    pub low_bits: bool,
    /// Type-local field supplying high address bits, when hardware has one.
    #[serde(default)]
    pub high_field: Option<String>,
}

/// A type-local status-to-clear relation; several status views may share a clear.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct InterruptPair {
    pub status: String,
    pub clear: String,
    pub sources: Vec<String>,
}

/// The values a write may give a field, inclusive.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct WriteRange {
    pub min: u32,
    pub max: u32,
}

/// A sourced access to a strict subrange of one field of an analog byte.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct View {
    pub name: String,
    pub field: String,
    pub bits: String,
    pub sources: Vec<String>,
}

/// A repeated group of registers.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Group {
    /// Holds one `%s`, the element's index.
    pub name: String,
    pub offset: u32,
    pub count: u32,
    pub stride: u32,
    #[serde(default)]
    pub description: Option<String>,
    pub registers: Vec<Register>,
}

/// A command register: its starts, qualifiers and held bits.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Command {
    /// `REGISTER` or `GROUP.REGISTER`.
    pub register: String,
    pub commands: Vec<String>,
    #[serde(default)]
    pub qualifiers: Vec<String>,
    #[serde(default)]
    pub held: Vec<String>,
    pub sources: Vec<String>,
}

/// A self-clearing bit outside a command register that software sets to
/// request one hardware action and the hardware clears when it accepts it:
/// a read-modify-write of its register may write back the value it read,
/// as the vendor's own read-modify-writes do.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Doorbell {
    /// `REGISTER` or `GROUP.REGISTER`.
    pub register: String,
    pub field: String,
    pub sources: Vec<String>,
}

/// The chip root: includes, instances, interrupts, the analog-I2C space,
/// the devices behind command ports, RAM regions and the placement of
/// memory layouts.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RootFile {
    pub schema: u32,
    pub chip: String,
    /// The chip's shared dictionaries and flag sets, relative to the root.
    #[serde(default)]
    pub definitions: Option<String>,
    pub types: Vec<String>,
    #[serde(default)]
    pub layouts: Vec<String>,
    #[serde(default)]
    pub instances: Vec<Instance>,
    #[serde(default)]
    pub interrupts: Vec<Interrupt>,
    pub interrupt_sources: InterruptSources,
    #[serde(default)]
    pub unbound_interrupts: Vec<UnboundInterrupt>,
    #[serde(default)]
    pub shared_controls: Vec<SharedControl>,
    #[serde(default)]
    pub gate_groups: Vec<GateGroup>,
    #[serde(default)]
    pub clock_sources: Vec<ClockSource>,
    #[serde(default)]
    pub analog_i2c: AnalogSpace,
    #[serde(default)]
    pub command_port: CommandPortSpace,
    #[serde(default)]
    pub ram_regions: Vec<RamRegionRow>,
    #[serde(default)]
    pub layout_placements: Vec<LayoutPlacement>,
}

/// One MMIO instance of a type.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Instance {
    #[serde(default)]
    pub dim: Option<Dim>,
    pub name: String,
    #[serde(rename = "type")]
    pub block_type: String,
    pub base: u64,
    pub extent: Extent,
    pub sources: Vec<String>,
    #[serde(default)]
    pub clocks: Vec<Control>,
    #[serde(default)]
    pub resets: Vec<Control>,
    #[serde(default)]
    pub muxes: Vec<Mux>,
    /// Each hart reaches its own copy of the instance's words at the same
    /// address.
    #[serde(default)]
    pub hart_local: Option<Sourced>,
}

/// A fixed gate or reset link to an expanded MMIO field identity.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Control {
    pub role: String,
    pub field: String,
    pub sources: Vec<String>,
}

/// A selector and its sourced input encodings. Unlisted encodings are unknown.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Mux {
    pub role: String,
    pub field: String,
    pub inputs: BTreeMap<String, String>,
    pub sources: Vec<String>,
}

/// One field shared by exactly these distinct MMIO instances.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SharedControl {
    pub name: String,
    pub field: String,
    pub instances: Vec<String>,
    pub sources: Vec<String>,
}

/// A vendor's fixed group of gate bits, independent of its consumers.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct GateGroup {
    pub name: String,
    pub fields: Vec<String>,
    pub sources: Vec<String>,
}

/// A clock-tree source; only known frequency and parent facts are stated.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ClockSource {
    pub name: String,
    #[serde(default)]
    pub frequency_hz: Option<u64>,
    #[serde(default)]
    pub parent: Option<String>,
    pub sources: Vec<String>,
}

/// All interrupt numbers are in `0..count`, each bound or explicitly unbound.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct InterruptSources {
    pub count: u32,
    pub sources: Vec<String>,
}

/// A source whose hardware owner or output is not established.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct UnboundInterrupt {
    pub source: u16,
    pub name: String,
    pub reason: String,
    pub sources: Vec<String>,
}

/// The size of an instance's window; a `partial` one is the part the
/// sources show, with its own sources.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Extent {
    pub size: u64,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub sources: Vec<String>,
}

/// One interrupt source of the chip, bound to an instance.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Interrupt {
    pub name: String,
    pub source: u16,
    pub instance: String,
    #[serde(default)]
    pub output: Option<String>,
    pub sources: Vec<String>,
}

/// The analog-I2C address space.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AnalogSpace {
    #[serde(default)]
    pub instances: Vec<AnalogInstance>,
}

/// One analog-I2C block, addressed by its code.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AnalogInstance {
    pub name: String,
    #[serde(rename = "type")]
    pub block_type: String,
    pub code: u8,
    pub sources: Vec<String>,
    #[serde(default)]
    pub routes: Vec<crate::analog::Route>,
}

/// The devices reached through a memory controller's command port.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct CommandPortSpace {
    #[serde(default)]
    pub instances: Vec<CommandPortInstance>,
}

/// One device behind a command port: its registers are the `byte-registers`
/// type the part's facts name for it, by index.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct CommandPortInstance {
    pub name: String,
    /// The MMIO instance whose user transactions reach the device.
    pub port: String,
    /// Which of the part's devices it is.
    pub device: PartDevice,
    pub sources: Vec<String>,
}

/// A device the part's package holds beside the SoC, as its facts name it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum PartDevice {
    /// The `psram` device's unit (`[[part.devices]]`).
    Psram,
}

impl PartDevice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Psram => "psram",
        }
    }
}

/// A RAM region memory layouts are placed in, as the root writes it: a
/// place of the chip facts' memory map by its name (`memory`), whose
/// bounds are the facts', or a region stated by its bounds in a `view`,
/// with its `sources`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RamRegionRow {
    pub name: String,
    #[serde(default)]
    pub memory: Option<oer_tools_chip_facts::MemoryPlace>,
    #[serde(default)]
    pub view: Option<AddressView>,
    #[serde(default)]
    pub base: Option<u64>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub sources: Vec<String>,
}

/// Whose address a stated region's base is.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum AddressView {
    /// The CPU's: an address of its memory map.
    Cpu,
    /// A bus master's own, the instance named (`{ bus = "WIFI_MAC" }`): the
    /// same memory may lie elsewhere in the CPU's map, or nowhere in it.
    Bus(String),
}

/// A RAM region memory layouts are placed in, resolved: its bounds and
/// where they come from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RamRegion {
    pub name: String,
    pub base: u64,
    pub size: u64,
    pub origin: RegionOrigin,
}

/// Where a RAM region's bounds come from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegionOrigin {
    /// The chip facts' place of this name, in the CPU's view.
    Facts(oer_tools_chip_facts::MemoryPlace),
    /// The root's own statement, in its view, with its sources.
    Stated {
        view: AddressView,
        sources: Vec<String>,
    },
}

/// The RAM regions one memory layout lies in.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LayoutPlacement {
    pub layout: String,
    pub regions: Vec<String>,
}
