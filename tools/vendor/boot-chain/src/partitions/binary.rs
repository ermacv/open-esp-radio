//! The binary partition table of a [`PartitionTable`]'s rows (the one
//! reader of the CSV), and the check of a binary table an ESP-IDF build
//! writes.
//!
//! Format facts only; this is an independent implementation, not an ESP-IDF port.
//! SOURCE: ESP-IDF 4d59230ddff16327812782151ef0afef202dc6d7 (the esp32c5
//! artifacts.toml pin), components/partition_table/gen_esp32part.py:
//! PartitionDefinition.STRUCT_FORMAT, ALIGNMENT and
//! PartitionTable.{from_binary,to_binary}.
//! SOURCE: the same pin, components/bootloader_support/include/esp_flash_partitions.h:
//! esp_partition_info_t, ESP_PARTITION_MAGIC, ESP_PARTITION_MAGIC_MD5,
//! ESP_PARTITION_MD5_OFFSET, ESP_PARTITION_TABLE_MAX_LEN and PART_FLAG_*.

use alloc::{format, string::String, vec, vec::Vec};
use core::fmt;

use md5::{Digest as _, Md5};
use oer_portable_wire::{Reader, Writer};

use super::{PartitionKind as Kind, PartitionTable};
use crate::second_stage::PartitionFormat;

// SOURCE: gen_esp32part.py, MAX_PARTITION_LENGTH, MD5_PARTITION_BEGIN and
// PartitionDefinition.STRUCT_FORMAT; esp_flash_partitions.h, ESP_PARTITION_MAGIC*.
const RECORD_BYTES: usize = 32;
const TABLE_BYTES: usize = 0xc00;
const MAGIC: u16 = 0x50aa;
const MD5_MAGIC: u16 = 0xebeb;
const MAX_PARTITIONS: usize = TABLE_BYTES / RECORD_BYTES - 2; // MD5 and end marker.

// SOURCE: esp_flash_partitions.h, esp_partition_info_t; gen_esp32part.py,
// PartitionDefinition.STRUCT_FORMAT specifies little-endian byte order.
oer_portable_wire::bitfield! {
    struct Header[12] (little) {
        magic, with_magic: {u16} = 0..16;
        kind, with_kind: {u8} = 16..24;
        subtype, with_subtype: {u8} = 24..32;
        offset, with_offset: {u32} = 32..64;
        size, with_size: {u32} = 64..96;
    }
}

// SOURCE: esp_flash_partitions.h, PART_FLAG_ENCRYPTED and PART_FLAG_READONLY.
// Unknown bits remain in the value when a binary table is read and written.
oer_portable_wire::bitfield! {
    struct Flags[4] (little) {
        encrypted, with_encrypted: bool = 0..1;
        readonly, with_readonly: bool = 1..2;
    }
}

#[derive(Debug)]
pub(super) enum Error {
    Overflow,
    UnknownType(String),
    Label,
    ZeroSize,
    Alignment,
    Overlap,
    DuplicateLabel,
    Empty,
    Length(usize),
    TooMany,
    Wire(oer_portable_wire::Error),
    Magic(u16),
    Md5Record,
    Md5Mismatch,
    MissingEnd,
    TrailingData,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow => f.write_str("partition end address overflows"),
            Self::UnknownType(value) => write!(f, "unsupported partition type `{value}`"),
            Self::Label => {
                f.write_str("partition label must be nonempty UTF-8, at most 16 bytes, without NUL")
            }
            Self::ZeroSize => f.write_str("partition size must be nonzero"),
            Self::Alignment => f.write_str("partition offset is not aligned for its type"),
            Self::Overlap => f.write_str("partitions overlap"),
            Self::DuplicateLabel => f.write_str("partition labels are not unique"),
            Self::Empty => f.write_str("partition table is empty"),
            Self::Length(length) => write!(
                f,
                "partition table length {length} must be a nonzero multiple of 32, at most 0xc00"
            ),
            Self::TooMany => f.write_str("partition table has too many entries"),
            Self::Wire(oer_portable_wire::Error::Truncated {
                required,
                remaining,
            }) => write!(
                f,
                "partition field: {required} bytes needed, {remaining} left"
            ),
            Self::Wire(oer_portable_wire::Error::ValueOutOfRange) => {
                f.write_str("partition field: a value out of its range")
            }
            Self::Wire(oer_portable_wire::Error::LengthOverflow) => {
                f.write_str("partition field: a length overflows")
            }
            Self::Magic(magic) => write!(f, "invalid partition magic 0x{magic:04x}"),
            Self::Md5Record => f.write_str("invalid or misplaced partition MD5 record"),
            Self::Md5Mismatch => f.write_str("partition MD5 mismatch"),
            Self::MissingEnd => f.write_str("partition table has no erased end marker"),
            Self::TrailingData => f.write_str("non-erased data after partition table end marker"),
        }
    }
}

impl core::error::Error for Error {}

impl From<oer_portable_wire::Error> for Error {
    fn from(error: oer_portable_wire::Error) -> Self {
        Self::Wire(error)
    }
}

type TableResult<T> = core::result::Result<T, Error>;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Entry {
    kind: Kind,
    subtype: u8,
    offset: u32,
    size: u32,
    label: [u8; 16],
    flags: Flags,
}

impl Entry {
    fn name(&self) -> TableResult<&str> {
        let length = self
            .label
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(self.label.len());
        let name = core::str::from_utf8(self.label.get(..length).ok_or(Error::Label)?)
            .map_err(|_| Error::Label)?;
        if name.is_empty() {
            return Err(Error::Label);
        }
        Ok(name)
    }
    fn end(&self) -> TableResult<u32> {
        self.offset.checked_add(self.size).ok_or(Error::Overflow)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Table {
    entries: Vec<Entry>,
    /// The rules its records keep.
    format: PartitionFormat,
}

impl Table {
    /// The records of `table`, in its order.
    pub(super) fn of(table: &PartitionTable, format: PartitionFormat) -> TableResult<Self> {
        let mut entries = Vec::new();
        for partition in table.partitions() {
            if entries.len() == MAX_PARTITIONS {
                return Err(Error::TooMany);
            }
            let mut label = [0; 16];
            Writer::new(&mut label).write(partition.name.as_bytes())?;
            entries.push(Entry {
                kind: partition.kind,
                subtype: partition.subtype,
                offset: partition.offset,
                size: partition.size,
                label,
                flags: Flags::from_bytes([0; 4])
                    .with_encrypted(partition.flags.encrypted)
                    .with_readonly(partition.flags.readonly),
            });
        }
        let table = Self { entries, format };
        table.validate()?;
        Ok(table)
    }

    pub(super) fn from_binary(bytes: &[u8], format: PartitionFormat) -> TableResult<Self> {
        if bytes.is_empty()
            || bytes.len() > TABLE_BYTES
            || !bytes.len().is_multiple_of(RECORD_BYTES)
        {
            return Err(Error::Length(bytes.len()));
        }
        let mut input = Reader::new(bytes);
        let mut entries = Vec::new();
        let mut digest = Md5::new();
        let mut has_md5 = false;
        while !input.is_empty() {
            let record = input.array::<RECORD_BYTES>()?;
            if record.iter().all(|byte| *byte == 0xff) {
                if input.remaining().iter().any(|byte| *byte != 0xff) {
                    return Err(Error::TrailingData);
                }
                let table = Self { entries, format };
                table.validate()?;
                return Ok(table);
            }
            let mut fields = Reader::new(record);
            let header = Header::from_bytes(fields.read()?);
            let magic = header.magic();
            if magic == MD5_MAGIC {
                let mut fields = Reader::new(record);
                fields.u16_le()?;
                if has_md5
                    || entries.is_empty()
                    || fields.take(14)?.iter().any(|byte| *byte != 0xff)
                {
                    return Err(Error::Md5Record);
                }
                if fields.array::<16>()? != digest.clone().finalize().as_slice() {
                    return Err(Error::Md5Mismatch);
                }
                has_md5 = true;
                continue;
            }
            if has_md5 {
                return Err(Error::Md5Record);
            }
            if magic != MAGIC {
                return Err(Error::Magic(magic));
            }
            if entries.len() == MAX_PARTITIONS {
                return Err(Error::TooMany);
            }
            entries.push(Entry {
                kind: Kind::from_raw(header.kind())
                    .ok_or_else(|| Error::UnknownType(format!("0x{:02x}", header.kind())))?,
                subtype: header.subtype(),
                offset: header.offset(),
                size: header.size(),
                label: fields.read()?,
                flags: Flags::from_bytes(fields.read()?),
            });
            digest.update(record);
        }
        Err(Error::MissingEnd)
    }

    pub(super) fn to_binary(&self) -> TableResult<Vec<u8>> {
        self.validate()?;
        let mut bytes = vec![0xff; TABLE_BYTES];
        let mut digest = Md5::new();
        let mut output = Writer::new(&mut bytes);
        for entry in &self.entries {
            let header = Header::from_bytes([0; 12])
                .with_magic(MAGIC)
                .with_kind(entry.kind.raw())
                .with_subtype(entry.subtype)
                .with_offset(entry.offset)
                .with_size(entry.size);
            let mut record = [0; RECORD_BYTES];
            let mut fields = Writer::new(&mut record);
            fields.write(&header.to_bytes())?;
            fields.write(&entry.label)?;
            fields.write(&entry.flags.to_bytes())?;
            digest.update(record);
            output.write(&record)?;
        }
        output.u16_le(MD5_MAGIC)?;
        output.write(&[0xff; 14])?;
        output.write(&digest.finalize())?;
        Ok(bytes)
    }

    fn validate(&self) -> TableResult<()> {
        if self.entries.is_empty() {
            return Err(Error::Empty);
        }
        if self.entries.len() > MAX_PARTITIONS {
            return Err(Error::TooMany);
        }
        for (index, entry) in self.entries.iter().enumerate() {
            entry.name()?;
            let end = entry.end()?;
            if entry.size == 0 {
                return Err(Error::ZeroSize);
            }
            if !entry
                .offset
                .is_multiple_of(entry.kind.alignment(self.format))
            {
                return Err(Error::Alignment);
            }
            for previous in self.entries.iter().take(index) {
                if entry.offset < previous.end()? && previous.offset < end {
                    return Err(Error::Overlap);
                }
                if entry.name()? == previous.name()? {
                    return Err(Error::DuplicateLabel);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
