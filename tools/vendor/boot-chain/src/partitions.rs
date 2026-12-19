//! The partitions: the table an image boots with, its format and the
//! meaning of its OTA data. A fact of the vendor's SDK, not of the chip.
//!
//! The table's content is the chip's one CSV beside its second stage
//! ([`file`]); this module is the one reader of that CSV
//! ([`PartitionTable::of`]), the writer and reader of its binary form with
//! its MD5 ([`PartitionTable::binary`], [`check_binary`]) and the OTA data
//! that selects an application slot ([`ota_selection`]).
//!
//! Format facts only; this is an independent implementation, not an
//! ESP-IDF port.
//! SOURCE: ESP-IDF 4d59230ddff16327812782151ef0afef202dc6d7 (the esp32c5
//! artifacts.toml pin), components/partition_table/gen_esp32part.py:
//! PartitionDefinition (its CSV columns), FLAGS, TYPES, SUBTYPES,
//! ALIGNMENT and parse_int.
//! SOURCE: the same pin, components/bootloader_support/include/esp_flash_partitions.h:
//! PART_TYPE_*, PART_SUBTYPE_DATA_OTA and PART_FLAG_*.
//!
//! A table holds exactly one application partition and exactly one OTA
//! data partition, and ends inside the flash its reader names
//! ([`PartitionTable::of`]).

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use oer_tools_chip_facts::{Error, Result, Source};

use crate::second_stage::PartitionFormat;

mod binary;
mod ota;

/// The S31's SDK's partition rules, as test data.
#[cfg(test)]
pub(crate) const FORMAT: PartitionFormat = PartitionFormat {
    application_alignment_bytes: core::num::NonZeroU32::new(0x10000).unwrap(),
    data_alignment_bytes: core::num::NonZeroU32::new(0x1000).unwrap(),
    ota_data_bytes: 0x2000,
};

/// The partition table of chip `chip`, relative to the root: its one table,
/// beside its second stage.
pub fn file(chip: &str) -> String {
    format!("{}/partitions/applications.csv", crate::directory(chip))
}

/// The partition table of chip `chip` that `source` reads, ending at or
/// below `flash_bytes`, the module's flash, under the rules of the second
/// stage beside it (`second-stage.toml`'s `[partitions]`).
pub fn read(source: &mut dyn Source, chip: &str, flash_bytes: u64) -> Result<PartitionTable> {
    let format = crate::second_stage::read(source, chip)?.partitions;
    let file = file(chip);
    let text = source.read(&file)?;
    PartitionTable::of(&file, &text, flash_bytes, format)
}

/// Fails unless `bytes` are a binary partition table under `format`: its
/// records, their MD5 and its end marker.
pub fn check_binary(bytes: &[u8], format: PartitionFormat) -> Result<()> {
    binary::Table::from_binary(bytes, format)
        .map(drop)
        .map_err(|error| Error::from(error.to_string()))
}

/// A label's bytes in the binary record.
// SOURCE: esp_flash_partitions.h, esp_partition_info_t.label[16].
pub const LABEL_BYTES: usize = 16;

/// A partition's type.
// SOURCE: esp_flash_partitions.h, PART_TYPE_APP and PART_TYPE_DATA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PartitionKind {
    App,
    Data,
}

impl PartitionKind {
    /// Its value in the binary record.
    pub fn raw(self) -> u8 {
        match self {
            Self::App => 0,
            Self::Data => 1,
        }
    }

    /// The kind of the binary record's value.
    pub fn from_raw(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::App),
            1 => Some(Self::Data),
            _ => None,
        }
    }

    /// The alignment its offsets keep under `format`.
    pub fn alignment(self, format: PartitionFormat) -> u32 {
        match self {
            Self::App => format.application_alignment_bytes.get(),
            Self::Data => format.data_alignment_bytes.get(),
        }
    }
}

/// A partition's flags, as the CSV names them.
// SOURCE: esp_flash_partitions.h, PART_FLAG_ENCRYPTED and PART_FLAG_READONLY.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PartitionFlags {
    pub encrypted: bool,
    pub readonly: bool,
}

/// One row of the table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Partition {
    /// Its label: nonempty, at most [`LABEL_BYTES`] bytes, without NUL.
    pub name: String,
    pub kind: PartitionKind,
    pub subtype: u8,
    pub offset: u32,
    pub size: u32,
    pub flags: PartitionFlags,
}

impl Partition {
    /// The first byte past it; [`PartitionTable::of`] refused a row whose
    /// end overflows.
    pub fn end(&self) -> u32 {
        self.offset.saturating_add(self.size)
    }
}

/// A row in the table's order: the application and the OTA data
/// partition are the table's own fields, each once.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Row {
    Application,
    Otadata,
    Other(Partition),
}

/// The partition table the facts name, read from its CSV.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PartitionTable {
    /// The CSV, relative to the repository root.
    pub file: String,
    rows: Vec<Row>,
    application: Partition,
    otadata: Partition,
    /// The rules it was read under.
    format: PartitionFormat,
}

impl PartitionTable {
    /// The table of `text`, the CSV `file`, under `format`: refused unless
    /// it holds exactly one application partition and exactly one OTA data
    /// partition of `format`'s size, and ends at or below `flash_bytes`,
    /// the module's flash.
    pub fn of(file: &str, text: &str, flash_bytes: u64, format: PartitionFormat) -> Result<Self> {
        let at = |message: String| Error::from(format!("{file}: {message}"));
        let mut rows = Vec::new();
        let mut application = None;
        let mut otadata = None;
        let mut seen: Vec<Partition> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index.saturating_add(1);
            let partition =
                row(line, format).map_err(|message| at(format!("line {number}: {message}")))?;
            for previous in &seen {
                if partition.offset < previous.end() && previous.offset < partition.end() {
                    return Err(at(format!(
                        "line {number}: `{}` overlaps `{}`",
                        partition.name, previous.name
                    )));
                }
                if partition.name == previous.name {
                    return Err(at(format!(
                        "line {number}: a second partition `{}`",
                        partition.name
                    )));
                }
            }
            if u64::from(partition.end()) > flash_bytes {
                return Err(at(format!(
                    "`{}` ends at {:#x}, past the module's {flash_bytes:#x} bytes of flash",
                    partition.name,
                    partition.end()
                )));
            }
            seen.push(partition.clone());
            // SOURCE: esp_flash_partitions.h, PART_SUBTYPE_DATA_OTA.
            let slot = match (partition.kind, partition.subtype) {
                (PartitionKind::App, _) => {
                    Some((&mut application, Row::Application, "application"))
                }
                (PartitionKind::Data, 0) => Some((&mut otadata, Row::Otadata, "OTA data")),
                (PartitionKind::Data, _) => None,
            };
            match slot {
                Some((held, marker, what)) => {
                    if held.is_some() {
                        return Err(at(format!(
                            "a second {what} partition, `{}`: a table holds one",
                            partition.name
                        )));
                    }
                    *held = Some(partition);
                    rows.push(marker);
                }
                None => rows.push(Row::Other(partition)),
            }
        }
        let application =
            application.ok_or_else(|| at("no application partition: a table holds one".into()))?;
        let otadata =
            otadata.ok_or_else(|| at("no OTA data partition: a table holds one".into()))?;
        if format.ota_data_bytes < ota::ENTRY_BYTES {
            return Err(at(format!(
                "the SDK's OTA data of {:#x} bytes cannot hold its {}-byte entry",
                format.ota_data_bytes,
                ota::ENTRY_BYTES
            )));
        }
        if otadata.size != format.ota_data_bytes {
            return Err(at(format!(
                "the OTA data partition `{}` holds {:#x} bytes, not the SDK's {:#x}",
                otadata.name, otadata.size, format.ota_data_bytes
            )));
        }
        Ok(Self {
            file: file.into(),
            rows,
            application,
            otadata,
            format,
        })
    }

    /// The partition an image's application is written to.
    pub fn application(&self) -> &Partition {
        &self.application
    }

    /// The OTA data partition, which selects the application slot.
    pub fn otadata(&self) -> &Partition {
        &self.otadata
    }

    /// The binary form of the table: its records in the table's order and
    /// their MD5 record.
    pub fn binary(&self) -> Result<Vec<u8>> {
        binary::Table::of(self, self.format)
            .and_then(|table| table.to_binary())
            .map_err(|error| Error::from(error.to_string()))
    }

    /// The OTA data that makes the second stage boot application slot
    /// `slot` (0 for `ota_0`, 1 for `ota_1`): the whole OTA data partition.
    pub fn ota_selection(&self, slot: u8) -> Result<Vec<u8>> {
        let bytes = usize::try_from(self.format.ota_data_bytes)
            .map_err(|_| "the OTA data's size fits the host's memory")?;
        Ok(ota::selection(slot, bytes))
    }

    /// Every partition, in the table's order.
    pub fn partitions(&self) -> impl Iterator<Item = &Partition> {
        self.rows.iter().map(|row| match row {
            Row::Application => &self.application,
            Row::Otadata => &self.otadata,
            Row::Other(partition) => partition,
        })
    }
}

/// One CSV line: `name, type, subtype, offset, size[, flags]`.
fn row(text: &str, format: PartitionFormat) -> core::result::Result<Partition, String> {
    let fields: Vec<&str> = text.split(',').map(str::trim).collect();
    let (name, kind, subtype, offset, size, flags) = match fields.as_slice() {
        [name, kind, subtype, offset, size] => (*name, *kind, *subtype, *offset, *size, ""),
        [name, kind, subtype, offset, size, flags] => {
            (*name, *kind, *subtype, *offset, *size, *flags)
        }
        _ => return Err("expected name,type,subtype,offset,size[,flags]".into()),
    };
    if name.is_empty() || name.len() > LABEL_BYTES || name.contains('\0') {
        return Err(format!(
            "the label `{name}` is not 1 to {LABEL_BYTES} bytes without NUL"
        ));
    }
    let kind = match kind {
        "app" => PartitionKind::App,
        "data" => PartitionKind::Data,
        _ => number(kind)
            .ok()
            .and_then(|raw| u8::try_from(raw).ok())
            .and_then(PartitionKind::from_raw)
            .ok_or_else(|| format!("unsupported partition type `{kind}`"))?,
    };
    let mut flag_bits = PartitionFlags::default();
    for flag in flags.split(':').filter(|flag| !flag.is_empty()) {
        match flag {
            "encrypted" => flag_bits.encrypted = true,
            "readonly" => flag_bits.readonly = true,
            _ => return Err(format!("unknown partition flag `{flag}`")),
        }
    }
    let partition = Partition {
        name: name.into(),
        kind,
        subtype: subtype_number(kind, subtype)?,
        offset: number(offset)?,
        size: number(size)?,
        flags: flag_bits,
    };
    if partition.size == 0 {
        return Err(format!("`{name}` has size 0"));
    }
    if partition.offset.checked_add(partition.size).is_none() {
        return Err(format!("`{name}` ends past 4 GiB"));
    }
    if !partition.offset.is_multiple_of(kind.alignment(format)) {
        return Err(format!(
            "`{name}` at {:#x} is not aligned to {:#x}",
            partition.offset,
            kind.alignment(format)
        ));
    }
    Ok(partition)
}

// SOURCE: gen_esp32part.py, SUBTYPES and MIN_PARTITION_SUBTYPE_APP_OTA:
// the names the tables use, plus numeric subtypes kept verbatim.
fn subtype_number(kind: PartitionKind, text: &str) -> core::result::Result<u8, String> {
    let unknown = || format!("unsupported partition subtype `{text}`");
    match (kind, text) {
        (PartitionKind::App, "factory") | (PartitionKind::Data, "ota") => Ok(0),
        (PartitionKind::Data, "phy") => Ok(1),
        (PartitionKind::Data, "nvs") => Ok(2),
        (PartitionKind::App, text) if text.starts_with("ota_") => {
            let slot = text
                .strip_prefix("ota_")
                .and_then(|slot| slot.parse::<u8>().ok())
                .filter(|slot| *slot < 16)
                .ok_or_else(unknown)?;
            Ok(slot.saturating_add(0x10))
        }
        _ => number(text)
            .ok()
            .and_then(|raw| u8::try_from(raw).ok())
            .ok_or_else(unknown),
    }
}

// SOURCE: gen_esp32part.py, parse_int: decimal or hex, and K/M byte-size
// suffixes.
fn number(text: &str) -> core::result::Result<u32, String> {
    let invalid = || format!("invalid partition number `{text}`");
    let (digits, multiplier) = match text.as_bytes().last() {
        Some(b'k' | b'K') => (text.get(..text.len().saturating_sub(1)), 1024),
        Some(b'm' | b'M') => (text.get(..text.len().saturating_sub(1)), 1024 * 1024),
        _ => (Some(text), 1),
    };
    let digits = digits.ok_or_else(invalid)?;
    let (digits, radix) = match digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        Some(hex) => (hex, 16),
        None => (digits, 10),
    };
    u32::from_str_radix(digits, radix)
        .ok()
        .and_then(|value| value.checked_mul(multiplier))
        .ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "# Name, Type, SubType, Offset, Size, Flags\n\
        nvs,      data, nvs,      0x9000,   0x4000,\n\
        otadata,  data, ota,      0xd000,   8k,\n\
        phy_init, data, phy,      0xf000,   0x1000,\n\
        ota_0,    app,  ota_0,    0x10000,  0xff0000, readonly\n";
    const FLASH: u64 = 16 << 20;

    #[test]
    fn a_table_keeps_its_rows_in_order_and_names_its_two_partitions() {
        let table = PartitionTable::of("t.csv", TABLE, FLASH, FORMAT).unwrap();
        let rows: Vec<_> = table
            .partitions()
            .map(|p| (p.name.as_str(), p.kind, p.subtype, p.offset, p.size))
            .collect();
        assert_eq!(
            rows,
            [
                ("nvs", PartitionKind::Data, 2, 0x9000, 0x4000),
                ("otadata", PartitionKind::Data, 0, 0xd000, 0x2000),
                ("phy_init", PartitionKind::Data, 1, 0xf000, 0x1000),
                ("ota_0", PartitionKind::App, 0x10, 0x10000, 0xff_0000),
            ]
        );
        assert_eq!(table.application().name, "ota_0");
        assert!(table.application().flags.readonly);
        assert_eq!(table.otadata().offset, 0xd000);
        assert_eq!(table.file, "t.csv");
    }

    #[test]
    fn a_table_without_exactly_one_of_each_is_refused() {
        for empty in ["", "# only a comment\n"] {
            assert!(
                PartitionTable::of("t.csv", empty, FLASH, FORMAT).is_err(),
                "{empty:?}"
            );
        }
        let no_app = "otadata, data, ota, 0xd000, 0x2000\n";
        assert!(
            PartitionTable::of("t.csv", no_app, FLASH, FORMAT)
                .unwrap_err()
                .to_string()
                .contains("no application partition")
        );
        let no_ota = "ota_0, app, ota_0, 0x10000, 0x10000\n";
        assert!(
            PartitionTable::of("t.csv", no_ota, FLASH, FORMAT)
                .unwrap_err()
                .to_string()
                .contains("no OTA data partition")
        );
        let two_apps = format!("{TABLE}ota_1, app, ota_1, 0x1000000, 0x10000\n");
        assert!(
            PartitionTable::of("t.csv", &two_apps, 32 << 20, FORMAT)
                .unwrap_err()
                .to_string()
                .contains("a second application partition, `ota_1`")
        );
        let two_ota = format!("{TABLE}otadata2, data, ota, 0x1000000, 0x2000\n");
        assert!(
            PartitionTable::of("t.csv", &two_ota, 32 << 20, FORMAT)
                .unwrap_err()
                .to_string()
                .contains("a second OTA data partition")
        );
    }

    #[test]
    fn a_table_past_the_module_s_flash_is_refused() {
        let error = PartitionTable::of("t.csv", TABLE, 8 << 20, FORMAT).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("`ota_0` ends at 0x1000000, past the module's 0x800000 bytes"),
            "{error}"
        );
        // Ending exactly at the flash's end is inside it.
        assert!(PartitionTable::of("t.csv", TABLE, FLASH, FORMAT).is_ok());
    }

    #[test]
    fn a_malformed_row_is_refused_with_its_line() {
        for (row, message) in [
            ("x, data, nvs, 0x9000", "expected name,type"),
            (", data, nvs, 0x9000, 0x1000", "label"),
            ("seventeen_bytes_x, data, nvs, 0x9000, 0x1000", "label"),
            (
                "x, code, nvs, 0x9000, 0x1000",
                "unsupported partition type `code`",
            ),
            (
                "x, data, nvs, 0x9000, 0x1000, secret",
                "unknown partition flag",
            ),
            (
                "x, app, ota_16, 0x20000, 0x1000",
                "unsupported partition subtype",
            ),
            ("x, data, nvs, 0x9000, 0", "has size 0"),
            ("x, data, nvs, 0x9001, 0x1000", "not aligned"),
            ("x, app, factory, 0x18000, 0x1000", "not aligned"),
            ("x, data, nvs, 0xg, 0x1000", "invalid partition number"),
            ("x, data, nvs, 0xfffff000, 0x2000", "past 4 GiB"),
            ("x, data, nvs, 0x9000, 4K,,", "expected name,type"),
            ("x\0y, data, nvs, 0x9000, 0x1000", "label"),
            (
                "x, 256, 0, 0x9000, 0x1000",
                "unsupported partition type `256`",
            ),
            (
                "x, app, 256, 0x20000, 0x1000",
                "unsupported partition subtype `256`",
            ),
            (
                "x, data, nvs, 0x100000000, 0x1000",
                "invalid partition number",
            ),
            ("x, data, nvs, 0x9000, 4194304K", "invalid partition number"),
        ] {
            let text = format!("{TABLE}{row}\n");
            let error = PartitionTable::of("t.csv", &text, u64::MAX, FORMAT)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("line 6") && error.contains(message),
                "{row}: {error}"
            );
        }
        let overlap = format!("{TABLE}x, data, nvs, 0xa000, 0x1000\n");
        assert!(
            PartitionTable::of("t.csv", &overlap, FLASH, FORMAT)
                .unwrap_err()
                .to_string()
                .contains("`x` overlaps `nvs`")
        );
        let twice = format!("{TABLE}nvs, data, nvs, 0x2000000, 0x1000\n");
        assert!(
            PartitionTable::of("t.csv", &twice, u64::MAX, FORMAT)
                .unwrap_err()
                .to_string()
                .contains("a second partition `nvs`")
        );
    }

    #[test]
    fn the_table_encodes_its_rows_and_their_md5() {
        let table = PartitionTable::of(
            "table.csv",
            "# Name, Type, SubType, Offset, Size, Flags\n\
             nvs, data, nvs, 0x9000, 0x4000,\n\
             otadata, data, ota, 0xd000, 0x2000,\n\
             ota_0, app, ota_0, 0x10000, 0x100000,\n",
            FLASH,
            FORMAT,
        )
        .unwrap();
        let binary = table.binary().unwrap();
        // Three 32-byte records in the table's order, then the MD5 record and
        // erased flash.
        assert_eq!(binary.len(), 0xc00);
        assert_eq!(&binary[..2], &[0xaa, 0x50]);
        assert_eq!(&binary[12..15], b"nvs");
        assert_eq!(&binary[32 + 12..32 + 19], b"otadata");
        assert_eq!(&binary[64 + 12..64 + 17], b"ota_0");
        assert_eq!(&binary[96..98], &[0xeb, 0xeb]);
        check_binary(&binary, FORMAT).unwrap();
    }

    #[test]
    fn only_a_binary_partition_table_is_one() {
        let table = PartitionTable::of("t.csv", TABLE, FLASH, FORMAT).unwrap();
        check_binary(&table.binary().unwrap(), FORMAT).unwrap();
        assert!(check_binary(b"application", FORMAT).is_err());
        assert!(check_binary(&[0xff; 0xc00], FORMAT).is_err());
    }

    #[test]
    fn the_sdk_s_rules_are_read_not_written() {
        // The OTA data partition is the SDK's size, and holds the entry.
        let small = TABLE.replace("0xd000,   8k", "0xd000,   4k");
        let error = PartitionTable::of("t.csv", &small, FLASH, FORMAT)
            .unwrap_err()
            .to_string();
        assert!(error.contains("not the SDK's 0x2000"), "{error}");
        // Larger than the SDK's is refused too.
        let large = "otadata,  data, ota,      0xd000,   16k,\n\
            phy_init, data, phy,      0x11000,  0x1000,\n\
            ota_0,    app,  ota_0,    0x20000,  0xfe0000,\n";
        let error = PartitionTable::of("t.csv", large, FLASH, FORMAT)
            .unwrap_err()
            .to_string();
        assert!(error.contains("not the SDK's 0x2000"), "{error}");
        let tiny = PartitionFormat {
            ota_data_bytes: 16,
            ..FORMAT
        };
        let error = PartitionTable::of("t.csv", TABLE, FLASH, tiny)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot hold its 32-byte entry"), "{error}");
        // A data partition's offset is a multiple of the SDK's data
        // alignment: `nvs` at 0x9000 is not one of 0x2000.
        let coarse = PartitionFormat {
            data_alignment_bytes: core::num::NonZeroU32::new(0x2000).unwrap(),
            ..FORMAT
        };
        let error = PartitionTable::of("t.csv", TABLE, FLASH, coarse)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("`nvs` at 0x9000 is not aligned to 0x2000"),
            "{error}"
        );
        // The selection fills the SDK's OTA data.
        let table = PartitionTable::of("t.csv", TABLE, FLASH, FORMAT).unwrap();
        assert_eq!(table.ota_selection(0).unwrap().len(), 0x2000);
    }

    #[test]
    fn a_chip_s_table_is_read_from_beside_its_second_stage() {
        const STAGE: &str =
            include_str!("../../../../chips/esp32s31/vendor/esp-idf/second-stage.toml");
        /// The table and a second stage whose application alignment is
        /// `alignment`.
        struct One(&'static str);
        impl Source for One {
            fn read(&mut self, path: &str) -> Result<String> {
                match path {
                    "chips/chip-x/vendor/esp-idf/partitions/applications.csv" => Ok(TABLE.into()),
                    "chips/chip-x/vendor/esp-idf/second-stage.toml" => Ok(STAGE.replace(
                        "application-alignment-bytes = 0x10000",
                        &format!("application-alignment-bytes = {}", self.0),
                    )),
                    other => Err(format!("{other} is not here").into()),
                }
            }
            fn files(&mut self, _: &str) -> Result<Vec<String>> {
                Ok(Vec::new())
            }
        }
        let table = read(&mut One("0x10000"), "chip-x", FLASH).unwrap();
        assert_eq!(
            table.file,
            "chips/chip-x/vendor/esp-idf/partitions/applications.csv"
        );
        assert_eq!(table.application().name, "ota_0");
        assert!(read(&mut One("0x10000"), "chip-x", 8 << 20).is_err());
        assert!(read(&mut One("0x10000"), "chip-y", FLASH).is_err());
        // The rules are the second stage's beside the table: under a
        // 128-KiB application alignment, `ota_0` at 0x10000 is refused.
        let error = read(&mut One("0x20000"), "chip-x", FLASH)
            .unwrap_err()
            .to_string();
        assert!(error.contains("is not aligned to 0x20000"), "{error}");
        let s31 = read(&mut crate::tracked::Tracked, "esp32s31", FLASH).unwrap();
        assert_eq!(s31.application().offset, 0x10000);
    }

    #[test]
    fn numbers_take_hex_decimal_and_size_suffixes() {
        assert_eq!(number("0x10"), Ok(16));
        assert_eq!(number("0X10"), Ok(16));
        assert_eq!(number("10"), Ok(10));
        assert_eq!(number("4k"), Ok(4096));
        assert_eq!(number("1M"), Ok(1 << 20));
        assert!(number("4096M").is_err());
        assert!(number("k").is_err());
    }
}
