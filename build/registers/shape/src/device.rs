//! A part that a package, a module or a board carries beside the SoC, as its
//! unit's directory (`ip/<vendor>/<unit>`) holds it: `facts/type.toml`, its byte registers by index, its
//! commands, how a cache-side port maps its memory (`[mapped]`), the chip
//! select's times it needs (`[chip-select]`) and its latencies by its bus
//! clock (`[[speeds]]`), and `facts/sources.toml`, what they cite. Its
//! reading and its render read no file of a chip.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oer_host_os_files::FileSystem;
use serde::Deserialize;

use crate::{
    Error,
    bits::{count, parse},
    byte_registers::{self, Value},
    names,
    source::Sources,
};

#[cfg(test)]
mod tests;

/// The one space a device's registers are in.
pub(crate) const SPACE: &str = "byte-registers";

/// The device's type file.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeFile {
    #[serde(rename = "type")]
    header: Header,
    review: Review,
    #[serde(default)]
    registers: Vec<RegisterEntry>,
    #[serde(default)]
    commands: Vec<CommandEntry>,
    #[serde(default)]
    mapped: Option<MappedEntry>,
    #[serde(default, rename = "chip-select")]
    chip_select: Option<ChipSelectEntry>,
    #[serde(default)]
    speeds: Vec<SpeedEntry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    name: String,
    description: String,
    space: String,
    sources: Vec<String>,
}

/// How the type was reviewed; its sources are every entry's without its
/// own.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    sources: Vec<String>,
    provenance: String,
    accuracy: String,
    completeness: String,
    naming: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterEntry {
    name: String,
    offset: u8,
    width: u8,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    fields: Vec<FieldEntry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldEntry {
    name: String,
    bits: String,
    class: FieldClass,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    values: Vec<Value>,
}

/// Whether the device's code writes a field.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum FieldClass {
    Plain,
    ReadOnly,
}

/// One command of the device, as its type writes it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct CommandEntry {
    name: String,
    description: String,
    mode: ModeEntry,
    opcode: OpcodeEntry,
    #[serde(default)]
    address_bits: Option<u32>,
    dummy: DummyEntry,
    #[serde(default)]
    data: Option<DataEntry>,
    /// A read a cache-side port may send for each mapped read: its address
    /// is the cache's, its data the cache's line.
    #[serde(default)]
    mapped: bool,
    sources: Vec<String>,
}

/// How a cache-side port reaches the device's memory: one mode and address
/// for both directions, and each direction's command.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct MappedEntry {
    description: String,
    mode: ModeEntry,
    address_bits: u32,
    read: MappedCommandEntry,
    /// Absent for a memory the cache only reads.
    #[serde(default)]
    write: Option<MappedCommandEntry>,
    sources: Vec<String>,
}

/// One direction of the mapped access.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MappedCommandEntry {
    name: String,
    opcode: OpcodeEntry,
    dummy: DummyEntry,
}

/// The chip select's times the device needs, in bus clock cycles.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ChipSelectEntry {
    setup: u32,
    hold: u32,
    hold_delay: u32,
    sources: Vec<String>,
}

/// One speed grade: the dummy cycles of each command whose dummy is the
/// caller's, by its name, and the latency codes its fields take, by
/// `REGISTER.FIELD`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeedEntry {
    name: String,
    description: String,
    dummy: BTreeMap<String, u32>,
    fields: BTreeMap<String, u32>,
    sources: Vec<String>,
}

/// The lines and edges of a command's phases, as JESD251 names them.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
enum ModeEntry {
    #[serde(rename = "1S-1S-1S")]
    Single,
    #[serde(rename = "1S-1S-2S")]
    DualOutput,
    #[serde(rename = "1S-2S-2S")]
    DualIo,
    #[serde(rename = "1S-1S-4S")]
    QuadOutput,
    #[serde(rename = "1S-4S-4S")]
    QuadIo,
    #[serde(rename = "8D-8D-8D")]
    OctalDdr,
}

impl ModeEntry {
    /// The mode's value in the command port's crate.
    const fn rendered(self) -> &'static str {
        match self {
            Self::Single => "oer_portable_bus_contracts_command_port::SpiMode::Single",
            Self::DualOutput => "oer_portable_bus_contracts_command_port::SpiMode::DualOutput",
            Self::DualIo => "oer_portable_bus_contracts_command_port::SpiMode::DualIo",
            Self::QuadOutput => "oer_portable_bus_contracts_command_port::SpiMode::QuadOutput",
            Self::QuadIo => "oer_portable_bus_contracts_command_port::SpiMode::QuadIo",
            Self::OctalDdr => "oer_portable_bus_contracts_command_port::OctalDdr",
        }
    }

    /// The type of the mode's transactions.
    const fn kind(self) -> &'static str {
        match self {
            Self::OctalDdr => "oer_portable_bus_contracts_command_port::OctalDdr",
            Self::Single | Self::DualOutput | Self::DualIo | Self::QuadOutput | Self::QuadIo => {
                "oer_portable_bus_contracts_command_port::SpiMode"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpcodeEntry {
    bits: u32,
    value: u32,
}

/// A command's dummy cycles: a count, or the caller's (a latency that
/// follows the clock the caller chose).
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
enum DummyEntry {
    Cycles(u32),
    Named(DummyName),
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum DummyName {
    Caller,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DataEntry {
    direction: Direction,
    bits: DataBits,
}

/// A data phase's length: a count of bits, or the caller's (a read of as
/// many words as it asks).
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
enum DataBits {
    Bits(u32),
    Named(DummyName),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Direction {
    In,
    Out,
}

/// The longest command a transaction carries, in bits.
const OPCODE_BITS: u32 = 16;
/// The longest address, in bits.
const ADDRESS_BITS: u32 = 32;
/// The most dummy cycles.
const DUMMY_CYCLES: u32 = 64;
/// The longest chip-select time, in cycles.
const CHIP_SELECT_CYCLES: u32 = 32;
/// The most data bits out: one word.
const OUTPUT_BITS: u32 = 32;
/// The most data bits in: sixteen words.
const INPUT_BITS: u32 = 16 * 32;

/// A device's type, read and checked: what its crate's recipe renders.
#[derive(Clone, Debug)]
pub struct Device {
    file: TypeFile,
    registers: Vec<byte_registers::Register>,
}

impl Device {
    /// The two files the device at `directory` is read from, its facts:
    /// its type and its sources.
    pub fn files(directory: &Path) -> [PathBuf; 2] {
        let facts = directory.join("facts");
        [facts.join("type.toml"), facts.join("sources.toml")]
    }

    /// The device at `directory` in `fs`: its type, every entry checked and
    /// every source it cites one of its sources.
    ///
    /// # Errors
    ///
    /// A file does not read or parse, or an entry is refused.
    pub fn load(fs: &dyn FileSystem, directory: &Path) -> Result<Self, Error> {
        let [type_path, sources_path] = Self::files(directory);
        let sources = Sources::load(fs, &sources_path)?;
        let entity = type_path.display().to_string();
        let text = crate::read_text(fs, &type_path).map_err(|error| Error::new(&entity, error))?;
        let file: TypeFile = toml_edit::de::from_str(&text)
            .map_err(|error| Error::new(&entity, error.to_string()))?;
        Self::check(file, &sources)
    }

    /// The type's name.
    pub fn name(&self) -> &str {
        &self.file.header.name
    }

    fn check(file: TypeFile, sources: &Sources) -> Result<Self, Error> {
        let name = file.header.name.clone();
        let cite = |entity: &str, cited: &[String]| -> Result<(), Error> {
            match cited.iter().find(|id| !sources.contains(id)) {
                Some(id) => Err(Error::new(
                    entity,
                    format!("cites {id}, no source of the device"),
                )),
                None => Ok(()),
            }
        };
        if !names::valid(&name) {
            return Err(Error::new(&name, "the type's name is no identifier"));
        }
        if file.header.space != SPACE {
            return Err(Error::new(
                &name,
                format!(
                    "a device's registers are {SPACE}, not {}",
                    file.header.space
                ),
            ));
        }
        if file.review.sources.is_empty() {
            return Err(Error::new(&name, "the review cites no source"));
        }
        cite(&name, &file.header.sources)?;
        cite(&name, &file.review.sources)?;
        let mut registers = Vec::with_capacity(file.registers.len());
        let mut indices = BTreeSet::new();
        for register in &file.registers {
            let identity = format!("{name}.{}", register.name);
            if register.width != 8 {
                return Err(Error::new(&identity, "a byte register is 8 bits wide"));
            }
            if !indices.insert(register.offset) {
                return Err(Error::new(&identity, "its index is another register's"));
            }
            cite(&identity, &register.sources)?;
            let mut fields = Vec::with_capacity(register.fields.len());
            let mut used = 0u8;
            for field in &register.fields {
                let field_identity = format!("{identity}.{}", field.name);
                let (low, width) =
                    parse(&field.bits).map_err(|reason| Error::new(&field_identity, reason))?;
                let mask = 1_u64
                    .checked_shl(count(width))
                    .and_then(|one| one.checked_sub(1))
                    .and_then(|ones| ones.checked_shl(low.to_u32()))
                    .and_then(|mask| u8::try_from(mask).ok())
                    .ok_or_else(|| Error::new(&field_identity, "the field lies past its byte"))?;
                if used & mask != 0 {
                    return Err(Error::new(&field_identity, "the field overlaps another"));
                }
                used |= mask;
                cite(&field_identity, &field.sources)?;
                for value in &field.values {
                    if u64::from(value.value) >> count(width) != 0 {
                        return Err(Error::new(
                            &field_identity,
                            format!("its value {} does not fit it", value.name),
                        ));
                    }
                    cite(&field_identity, &value.sources)?;
                }
                fields.push(byte_registers::Field {
                    identity: field_identity,
                    name: field.name.clone(),
                    low,
                    width,
                    values: field.values.clone(),
                    sources: or(&field.sources, &file.review.sources),
                    description: describe(field),
                });
            }
            registers.push(byte_registers::Register {
                key: register.name.clone(),
                identity,
                address: format!("Address::new(0x{:x})", register.offset),
                sources: or(&register.sources, &file.review.sources),
                fields,
                views: Vec::new(),
            });
        }
        let mut commands = BTreeSet::new();
        for command in &file.commands {
            let identity = format!("{name}.{}", command.name);
            if !names::valid(&command.name) || !commands.insert(command.name.as_str()) {
                return Err(Error::new(
                    &identity,
                    "the command's name is no identifier or is taken",
                ));
            }
            if command.sources.is_empty() {
                return Err(Error::new(&identity, "the command cites no source"));
            }
            cite(&identity, &command.sources)?;
            check_opcode(&identity, command.opcode)?;
            if command
                .address_bits
                .is_some_and(|bits| bits == 0 || bits > ADDRESS_BITS)
            {
                return Err(Error::new(&identity, "its address is 1 to 32 bits"));
            }
            if let DummyEntry::Cycles(cycles) = command.dummy
                && cycles > DUMMY_CYCLES
            {
                return Err(Error::new(
                    &identity,
                    "its dummy phase is at most 64 cycles",
                ));
            }
            match command.data {
                Some(DataEntry {
                    direction,
                    bits: DataBits::Bits(bits),
                }) => {
                    let most = match direction {
                        Direction::In => INPUT_BITS,
                        Direction::Out => OUTPUT_BITS,
                    };
                    if bits == 0 || bits > most {
                        return Err(Error::new(
                            &identity,
                            format!("its data is 1 to {most} bits"),
                        ));
                    }
                }
                Some(DataEntry {
                    direction: Direction::Out,
                    bits: DataBits::Named(DummyName::Caller),
                }) => {
                    return Err(Error::new(
                        &identity,
                        "only a read's length may be the caller's",
                    ));
                }
                Some(DataEntry {
                    direction: Direction::In,
                    bits: DataBits::Named(DummyName::Caller),
                })
                | None => {}
            }
            if command.mapped {
                if file.mapped.is_some() {
                    return Err(Error::new(
                        &identity,
                        "a device states its mapped access once: by `[mapped]` or by its mapped reads",
                    ));
                }
                let reads = matches!(
                    command.data,
                    Some(DataEntry {
                        direction: Direction::In,
                        ..
                    })
                );
                if command.address_bits.is_none()
                    || !reads
                    || matches!(command.dummy, DummyEntry::Named(_))
                {
                    return Err(Error::new(
                        &identity,
                        "a mapped read has an address, reads data and fixes its dummy cycles",
                    ));
                }
            }
        }
        // A port takes the transactions of one kind of mode, the
        // transaction's type: a device's commands are of one.
        let kinds = file
            .commands
            .iter()
            .map(|command| command.mode.kind())
            .chain(file.mapped.iter().map(|mapped| mapped.mode.kind()))
            .collect::<BTreeSet<_>>();
        if kinds.len() > 1 {
            return Err(Error::new(
                &name,
                "a device's commands are of one kind of mode: 8D-8D-8D, or those of one edge",
            ));
        }
        let mut callers = BTreeSet::new();
        for command in &file.commands {
            if let DummyEntry::Named(DummyName::Caller) = command.dummy {
                callers.insert(command.name.as_str());
            }
        }
        if let Some(mapped) = &file.mapped {
            let identity = format!("{name}.mapped");
            if mapped.sources.is_empty() {
                return Err(Error::new(&identity, "the mapped access cites no source"));
            }
            cite(&identity, &mapped.sources)?;
            if mapped.address_bits == 0 || mapped.address_bits > ADDRESS_BITS {
                return Err(Error::new(&identity, "its address is 1 to 32 bits"));
            }
            for direction in core::iter::once(&mapped.read).chain(&mapped.write) {
                let identity = format!("{name}.{}", direction.name);
                if !names::valid(&direction.name) || !commands.insert(direction.name.as_str()) {
                    return Err(Error::new(
                        &identity,
                        "the command's name is no identifier or is taken",
                    ));
                }
                check_opcode(&identity, direction.opcode)?;
                match direction.dummy {
                    DummyEntry::Cycles(cycles) if cycles > DUMMY_CYCLES => {
                        return Err(Error::new(
                            &identity,
                            "its dummy phase is at most 64 cycles",
                        ));
                    }
                    DummyEntry::Cycles(_) => {}
                    DummyEntry::Named(DummyName::Caller) => {
                        callers.insert(direction.name.as_str());
                    }
                }
            }
        }
        if let Some(timing) = &file.chip_select {
            let identity = format!("{name}.chip-select");
            if timing.sources.is_empty() {
                return Err(Error::new(
                    &identity,
                    "the chip select's times cite no source",
                ));
            }
            cite(&identity, &timing.sources)?;
            if [timing.setup, timing.hold, timing.hold_delay]
                .iter()
                .any(|&cycles| cycles == 0 || cycles > CHIP_SELECT_CYCLES)
            {
                return Err(Error::new(
                    &identity,
                    "a chip select's time is 1 to 32 cycles",
                ));
            }
        }
        let mut speeds = BTreeSet::new();
        let mut latencies = None;
        for speed in &file.speeds {
            let identity = format!("{name}.{}", speed.name);
            if !names::valid(&speed.name) || !speeds.insert(speed.name.as_str()) {
                return Err(Error::new(
                    &identity,
                    "the speed's name is no identifier or is taken",
                ));
            }
            if speed.sources.is_empty() {
                return Err(Error::new(&identity, "the speed cites no source"));
            }
            cite(&identity, &speed.sources)?;
            if !speed
                .dummy
                .keys()
                .map(String::as_str)
                .eq(callers.iter().copied())
            {
                return Err(Error::new(
                    &identity,
                    "it states the dummy of each command whose dummy is the caller's, and no other",
                ));
            }
            if speed.dummy.values().any(|&cycles| cycles > DUMMY_CYCLES) {
                return Err(Error::new(
                    &identity,
                    "its dummy phase is at most 64 cycles",
                ));
            }
            let keys: Vec<&str> = speed.fields.keys().map(String::as_str).collect();
            if latencies.get_or_insert_with(|| keys.clone()) != &keys {
                return Err(Error::new(&identity, "every speed sets the same fields"));
            }
            for (path, &value) in &speed.fields {
                let width = field_width(&file.registers, path).ok_or_else(|| {
                    Error::new(&identity, format!("{path} is no field of the device"))
                })?;
                if u64::from(value) >> width != 0 {
                    return Err(Error::new(
                        &identity,
                        format!("its value of {path} does not fit it"),
                    ));
                }
            }
        }
        Ok(Self { file, registers })
    }

    /// The device's items: `Address`, `Field` and `Placed`, the module
    /// `registers` (a module per register, with its fields and
    /// dictionaries, under the type's review) and the module `commands`
    /// (a function per command that builds its transaction). The module
    /// that includes them is the registers' grandparent.
    ///
    /// # Errors
    ///
    /// Two registers or constants share a name, or a dictionary names no
    /// Rust variant.
    pub fn render(&self) -> Result<String, Error> {
        let header = &self.file.header;
        let review = &self.file.review;
        let mut output = String::from(
            "/// A register's index.\n\
             pub use oer_portable_bus_byte_registers::ByteIndex as Address;\n\
             /// One field of a byte register, whose values are `V`: a code, or the\n\
             /// dictionary of its named values.\n\
             pub type Field<V = u8> = oer_portable_bus_byte_registers::ByteField<Address, V>;\n\
             /// A value placed in one field of a byte register.\n\
             pub type Placed = oer_portable_bus_byte_registers::FieldValue<Address>;\n\n",
        );
        names::push_doc(&mut output, &header.description, "");
        crate::line(
            &mut output,
            format_args!(
                "///\n/// The type `{}`; reviewed: provenance {}, accuracy {}, completeness\n\
             /// {}, naming {}: its registers by index.\n///\n/// SOURCE: {}.\n\
             pub mod registers {{",
                header.name,
                review.provenance,
                review.accuracy,
                review.completeness,
                review.naming,
                header.sources.join(", "),
            ),
        );
        let prefix = names::prefix(
            self.file
                .registers
                .iter()
                .map(|register| register.name.as_str()),
        );
        byte_registers::render_registers(
            &mut output,
            &prefix,
            &self.registers,
            &mut BTreeMap::new(),
        )?;
        output.push_str("}\n\n");
        render_commands(&mut output, &self.file.commands)?;
        if let Some(mapped) = &self.file.mapped {
            render_mapped(&mut output, mapped);
        }
        render_mapped_reads(&mut output, &self.file.commands);
        if let Some(timing) = &self.file.chip_select {
            crate::line(
                &mut output,
                format_args!(
                    "/// The chip select's times the device needs around a transaction:\n\
                 /// setup {}, hold {} and hold delay {} bus clock cycles.\n///\n\
                 /// SOURCE: {}.\npub const CHIP_SELECT: oer_portable_bus_contracts_command_port::ChipSelectTiming =\n\
                 oer_portable_bus_contracts_command_port::ChipSelectTiming::constant::<{}, {}, {}>();\n",
                    timing.setup,
                    timing.hold,
                    timing.hold_delay,
                    timing.sources.join(", "),
                    timing.setup,
                    timing.hold,
                    timing.hold_delay,
                ),
            );
        }
        self.render_speeds(&mut output);
        Ok(output)
    }
}

impl Device {
    /// The speed rows: a struct `Speed` of the dummy of each command whose
    /// dummy is the caller's and the latency codes placed in their fields,
    /// and a constant per row.
    fn render_speeds(&self, output: &mut String) {
        let Some(first) = self.file.speeds.first() else {
            return;
        };
        output.push_str(
            "/// The device's latencies by its bus clock: a row per speed, each the\n\
             /// dummy cycles of the commands whose dummy is the caller's and the\n\
             /// latency codes that agree with them.\n\
             pub mod speeds {\n\
             use oer_portable_bus_contracts_command_port::Dummy;\n\n\
             /// One speed's row.\n\
             #[derive(Clone, Copy, Debug, Eq, PartialEq)]\n\
             pub struct Speed {\n",
        );
        for command in first.dummy.keys() {
            crate::line(
                output,
                format_args!(
                    "/// `{command}`'s dummy cycles.\npub {}: Dummy,",
                    names::ident(&names::snake(command))
                ),
            );
        }
        for path in first.fields.keys() {
            crate::line(
                output,
                format_args!(
                    "/// `{path}`'s code, placed.\npub {}: super::Placed,",
                    field_ident(path)
                ),
            );
        }
        output.push_str("}\n\n");
        for speed in &self.file.speeds {
            crate::line(output, format_args!("/// `{}`.", speed.name));
            names::push_doc(output, &speed.description, "");
            crate::line(
                output,
                format_args!(
                    "///\n/// SOURCE: {}.\npub const {}: Speed = Speed {{",
                    speed.sources.join(", "),
                    speed.name
                ),
            );
            for (command, cycles) in &speed.dummy {
                crate::line(
                    output,
                    format_args!(
                        "{}: Dummy::constant::<{cycles}>(),",
                        names::ident(&names::snake(command))
                    ),
                );
            }
            for (path, value) in &speed.fields {
                let (register, field) = path.split_once('.').unwrap_or((path, path));
                crate::line(
                    output,
                    format_args!(
                        "{}: match super::registers::{}::{field}.place({value}) {{\n\
                         Some(placed) => placed,\n\
                         None => panic!(\"the code fits its field\"),\n}},",
                        field_ident(path),
                        names::ident(&names::snake(register)),
                    ),
                );
            }
            output.push_str("};\n\n");
        }
        output.push_str("}\n");
    }
}

/// The member that holds the code of `REGISTER.FIELD`: `register_field`.
fn field_ident(path: &str) -> String {
    names::ident(&names::snake(&path.replace('.', "_")))
}

/// The mapped access as a function of the dummy cycles that are the
/// caller's.
fn render_mapped(output: &mut String, mapped: &MappedEntry) {
    let mut parameters = Vec::new();
    let mut command = |direction: &MappedCommandEntry| {
        let dummy = match direction.dummy {
            DummyEntry::Cycles(cycles) => format!("Dummy::constant::<{cycles}>()"),
            DummyEntry::Named(DummyName::Caller) => {
                let parameter = names::ident(&names::snake(&direction.name));
                parameters.push(format!("{parameter}: Dummy"));
                parameter
            }
        };
        format!(
            "MappedCommand {{\nopcode: Opcode::constant::<{}, 0x{:x}>(),\ndummy: {dummy},\n}}",
            direction.opcode.bits, direction.opcode.value
        )
    };
    let read = command(&mapped.read);
    let write = match &mapped.write {
        Some(write) => format!("MappedWrite::Command({})", command(write)),
        None => "MappedWrite::None".to_owned(),
    };
    let mode = mapped.mode.rendered();
    output.push_str(
        "/// How a cache-side port reaches the device's memory.\n\
         pub mod mapped {\n\
         use oer_portable_values_bounded::Index;\n\
         use oer_portable_bus_contracts_command_port::{Dummy, MappedAccess, MappedCommand, MappedWrite, Opcode};\n\n",
    );
    match &mapped.write {
        Some(write) => crate::line(
            output,
            format_args!(
                "/// The read `{}` and the write `{}`.",
                mapped.read.name, write.name
            ),
        ),
        None => crate::line(
            output,
            format_args!("/// The read `{}`; no mapped write.", mapped.read.name),
        ),
    }
    names::push_doc(output, &mapped.description, "");
    crate::line(
        output,
        format_args!(
            "///\n/// SOURCE: {}.\npub const fn access({}) -> MappedAccess<{}> {{\nMappedAccess {{\n\
             mode: {mode},\naddress_last_bit: Index::constant::<{}>(),\nread: {read},\n\
             write: {write},\n}}\n}}\n}}\n",
            mapped.sources.join(", "),
            parameters.join(", "),
            mapped.mode.kind(),
            mapped.address_bits.saturating_sub(1),
        ),
    );
}

/// The mapped reads, each a function that gives the access a cache-side
/// port writes to read the memory by it: no write.
fn render_mapped_reads(output: &mut String, commands: &[CommandEntry]) {
    let mut reads = commands.iter().filter(|command| command.mapped).peekable();
    if reads.peek().is_none() {
        return;
    }
    output.push_str(
        "/// How a cache-side port reads the device's memory: one access for each\n\
         /// read it may send.\n\
         pub mod mapped {\n\
         use oer_portable_values_bounded::Index;\n\
         use oer_portable_bus_contracts_command_port::{Dummy, MappedAccess, MappedCommand, MappedWrite, Opcode};\n\n",
    );
    for command in reads {
        let cycles = match command.dummy {
            DummyEntry::Cycles(cycles) => cycles,
            DummyEntry::Named(DummyName::Caller) => 0,
        };
        crate::line(
            output,
            format_args!(
                "/// The cache's reads by `{}`; no mapped write.\n///\n/// SOURCE: {}.\n\
                 pub const fn {}() -> MappedAccess<{}> {{\nMappedAccess {{\nmode: {},\n\
                 address_last_bit: Index::constant::<{}>(),\nread: MappedCommand {{\n\
                 opcode: Opcode::constant::<{}, 0x{:x}>(),\ndummy: Dummy::constant::<{cycles}>(),\n}},\n\
                 write: MappedWrite::None,\n}}\n}}\n",
                command.name,
                command.sources.join(", "),
                names::ident(&names::snake(&command.name)),
                command.mode.kind(),
                command.mode.rendered(),
                command.address_bits.unwrap_or(1).saturating_sub(1),
                command.opcode.bits,
                command.opcode.value,
            ),
        );
    }
    output.push_str("}\n");
}

/// The recipe of such a unit's block crate: the device at `directory` read from the host's
/// file system, its module written to `out/device.rs`; the files read,
/// for the recipe to track.
///
/// # Errors
///
/// The device does not load or render, or the module is not written.
pub fn render_into(directory: &Path, out: &Path) -> Result<[PathBuf; 2], Error> {
    let device = Device::load(&oer_host_os_files::Host, directory)?;
    let path = out.join("device.rs");
    std::fs::write(&path, device.render()?)
        .map_err(|error| Error::new(&path.display().to_string(), error))?;
    Ok(Device::files(directory))
}

/// An opcode is 1 to 16 bits and its value fits them.
fn check_opcode(identity: &str, opcode: OpcodeEntry) -> Result<(), Error> {
    let OpcodeEntry { bits, value } = opcode;
    if bits == 0 || bits > OPCODE_BITS || u64::from(value) >> bits != 0 {
        return Err(Error::new(
            identity,
            "its opcode is 1 to 16 bits and fits them",
        ));
    }
    Ok(())
}

/// The width of the field `REGISTER.FIELD` of `registers`, if it is one.
fn field_width(registers: &[RegisterEntry], path: &str) -> Option<u32> {
    let (register, field) = path.split_once('.')?;
    let field = registers
        .iter()
        .find(|entry| entry.name == register)?
        .fields
        .iter()
        .find(|entry| entry.name == field)?;
    parse(&field.bits).ok().map(|(_, width)| count(width))
}

/// A field's documentation: whether the device's code writes it, then
/// its description.
fn describe(field: &FieldEntry) -> Option<String> {
    let class = match field.class {
        FieldClass::Plain => None,
        FieldClass::ReadOnly => Some("Read-only: the device's code reads it and never writes it."),
    };
    match (class, &field.description) {
        (None, None) => None,
        (Some(class), None) => Some(class.to_owned()),
        (None, Some(description)) => Some(description.clone()),
        (Some(class), Some(description)) => Some(format!("{description}\n\n{class}")),
    }
}

/// `own`, or `fallback` when `own` is empty.
fn or(own: &[String], fallback: &[String]) -> Vec<String> {
    if own.is_empty() { fallback } else { own }.to_vec()
}

/// The commands as functions that build their transactions: the address,
/// the caller's dummy cycles and the output word are their parameters,
/// where the command has them.
fn render_commands(output: &mut String, commands: &[CommandEntry]) -> Result<(), Error> {
    if commands.is_empty() {
        return Ok(());
    }
    output.push_str(
        "/// The device's commands: each a function that builds its transaction.\n\
         pub mod commands {\n\
         use oer_portable_values_bounded::Index;\n\
         use oer_portable_bus_contracts_command_port::{AddressPhase, Data, Dummy, Opcode, Transaction};\n\n",
    );
    for command in commands {
        let mut parameters = Vec::new();
        let address = match command.address_bits {
            None => "AddressPhase::None".to_owned(),
            Some(bits) => {
                parameters.push("address: u32");
                format!(
                    "AddressPhase::Bits {{\nlast_bit: Index::constant::<{}>(),\nvalue: address,\n}}",
                    bits.saturating_sub(1)
                )
            }
        };
        let dummy = match command.dummy {
            DummyEntry::Cycles(cycles) => format!("Dummy::constant::<{cycles}>()"),
            DummyEntry::Named(DummyName::Caller) => {
                parameters.push("dummy: Dummy");
                String::new()
            }
        };
        let data = match command.data {
            None => "Data::None".to_owned(),
            Some(DataEntry {
                direction: Direction::In,
                bits: DataBits::Bits(bits),
            }) => format!(
                "Data::In {{\nlast_bit: Index::constant::<{}>(),\n}}",
                bits.saturating_sub(1)
            ),
            Some(DataEntry {
                direction: Direction::In,
                bits: DataBits::Named(DummyName::Caller),
            }) => {
                parameters.push(
                    "last_bit: Index<{ oer_portable_bus_contracts_command_port::INPUT_WORDS * 32 }>",
                );
                "Data::In { last_bit }".to_owned()
            }
            Some(DataEntry {
                direction: Direction::Out,
                bits: DataBits::Named(DummyName::Caller),
            }) => {
                return Err(Error::new(
                    &command.name,
                    "only a read's length may be the caller's",
                ));
            }
            Some(DataEntry {
                direction: Direction::Out,
                bits: DataBits::Bits(bits),
            }) => {
                parameters.push("word: u32");
                format!(
                    "Data::Out {{\nlast_bit: Index::constant::<{}>(),\nword,\n}}",
                    bits.saturating_sub(1)
                )
            }
        };
        let mode = command.mode.rendered();
        crate::line(output, format_args!("/// `{}`.", command.name));
        names::push_doc(output, &command.description, "");
        crate::line(
            output,
            format_args!(
                "///\n/// SOURCE: {}.\npub const fn {}({}) -> Transaction<{}> {{\nTransaction {{\n\
             mode: {mode},\nopcode: Opcode::constant::<{}, 0x{:x}>(),\naddress: {address},\n\
             {},\ndata: {data},\n}}\n}}\n",
                command.sources.join(", "),
                names::ident(&names::snake(&command.name)),
                parameters.join(", "),
                command.mode.kind(),
                command.opcode.bits,
                command.opcode.value,
                if dummy.is_empty() {
                    "dummy".to_owned()
                } else {
                    format!("dummy: {dummy}")
                },
            ),
        );
    }
    output.push_str("}\n");
    Ok(())
}
