//! A device a package, a module or a board carries beside the SoC, as its
//! directory holds it: `facts/type.toml`, its byte registers by index and
//! its commands, and `facts/sources.toml`, what they cite. Its reading
//! and its render read no file of a chip.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oer_tools_os_durable::FileSystem;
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
const SPACE: &str = "byte-registers";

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
    sources: Vec<String>,
}

/// The lines and edges of a command's phases, as JESD251 names them.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
enum ModeEntry {
    #[serde(rename = "8D-8D-8D")]
    OctalDdr,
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
    bits: u32,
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
            let OpcodeEntry { bits, value } = command.opcode;
            if bits == 0 || bits > OPCODE_BITS || u64::from(value) >> bits != 0 {
                return Err(Error::new(
                    &identity,
                    "its opcode is 1 to 16 bits and fits them",
                ));
            }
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
            if let Some(DataEntry { direction, bits }) = command.data {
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
             pub use oer_portable_byte_registers::ByteIndex as Address;\n\
             /// One field of a byte register, whose values are `V`: a code, or the\n\
             /// dictionary of its named values.\n\
             pub type Field<V = u8> = oer_portable_byte_registers::ByteField<Address, V>;\n\
             /// A value placed in one field of a byte register.\n\
             pub type Placed = oer_portable_byte_registers::FieldValue<Address>;\n\n",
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
        render_commands(&mut output, &self.file.commands);
        Ok(output)
    }
}

/// A device crate's recipe: the device at `directory` read from the host's
/// file system, its module written to `out/device.rs`; the files read,
/// for the recipe to track.
///
/// # Errors
///
/// The device does not load or render, or the module is not written.
pub fn render_into(directory: &Path, out: &Path) -> Result<[PathBuf; 2], Error> {
    let device = Device::load(&oer_tools_os_durable::Host, directory)?;
    let path = out.join("device.rs");
    std::fs::write(&path, device.render()?)
        .map_err(|error| Error::new(&path.display().to_string(), error))?;
    Ok(Device::files(directory))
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
fn render_commands(output: &mut String, commands: &[CommandEntry]) {
    if commands.is_empty() {
        return;
    }
    output.push_str(
        "/// The device's commands: each a function that builds its transaction.\n\
         pub mod commands {\n\
         use oer_portable_bounded::Index;\n\
         use oer_portable_command_port::{AddressPhase, Data, Dummy, Mode, Opcode, Transaction};\n\n",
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
                bits,
            }) => format!(
                "Data::In {{\nlast_bit: Index::constant::<{}>(),\n}}",
                bits.saturating_sub(1)
            ),
            Some(DataEntry {
                direction: Direction::Out,
                bits,
            }) => {
                parameters.push("word: u32");
                format!(
                    "Data::Out {{\nlast_bit: Index::constant::<{}>(),\nword,\n}}",
                    bits.saturating_sub(1)
                )
            }
        };
        let mode = match command.mode {
            ModeEntry::OctalDdr => "Mode::OctalDdr",
        };
        crate::line(output, format_args!("/// `{}`.", command.name));
        names::push_doc(output, &command.description, "");
        crate::line(
            output,
            format_args!(
                "///\n/// SOURCE: {}.\npub const fn {}({}) -> Transaction {{\nTransaction {{\n\
             mode: {mode},\nopcode: Opcode::constant::<{}, 0x{:x}>(),\naddress: {address},\n\
             {},\ndata: {data},\n}}\n}}\n",
                command.sources.join(", "),
                names::ident(&names::snake(&command.name)),
                parameters.join(", "),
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
}
