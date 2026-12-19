use super::*;
use crate::partitions::FORMAT;

const CSV: &str = "# Name,Type,SubType,Offset,Size,Flags\n\
    nvs,data,nvs,0x9000,16K,encrypted:readonly\n\
    otadata,1,0,0xd000,8k,\n\
    phy_init,data,phy,0xf000,4K,\n\
    ota_0,app,ota_0,0x10000,1M,\n";

fn table() -> Table {
    let facts =
        PartitionTable::of("table.csv", CSV, 16 << 20, FORMAT).expect("valid partition CSV");
    Table::of(&facts, FORMAT).expect("records of the facts' rows")
}

/// A record written field by field, without the facts.
fn entry(kind: Kind, subtype: u8, offset: u32, size: u32, name: &[u8]) -> Entry {
    let mut label = [0; 16];
    label[..name.len()].copy_from_slice(name);
    Entry {
        kind,
        subtype,
        offset,
        size,
        label,
        flags: Flags::from_bytes([0; 4]),
    }
}

#[test]
fn an_independently_encoded_binary_fixture_is_read_and_written() {
    // A test-owned NVS entry encoded directly from the sourced field layout;
    // its MD5 was computed independently of this module with Python hashlib.
    let record = *b"\xaa\x50\x01\x02\x00\x90\x00\x00\x00\x40\x00\x00nvs\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x03\x00\x00\x00";
    let digest = *b"\x0b\xe0\xd6\x3f\xe9\x7d\x8c\x59\x5e\x47\x20\xe7\x7e\x7e\x0d\x81";
    let mut binary = record.to_vec();
    binary.extend_from_slice(&[0xeb, 0xeb]);
    binary.extend_from_slice(&[0xff; 14]);
    binary.extend_from_slice(&digest);
    binary.extend_from_slice(&[0xff; 32]);
    let decoded = Table::from_binary(&binary, FORMAT).expect("independent binary fixture");
    let mut nvs = entry(Kind::Data, 2, 0x9000, 0x4000, b"nvs");
    nvs.flags = Flags::from_bytes([3, 0, 0, 0]);
    assert_eq!(
        decoded,
        Table {
            entries: vec![nvs],
            format: FORMAT,
        }
    );
    assert!(
        decoded
            .to_binary()
            .expect("encode independent fixture")
            .starts_with(&binary)
    );
}

#[test]
fn the_facts_rows_and_their_binary_round_trip_every_field() {
    let original = table();
    let bytes = original.to_binary().expect("encode partition table");
    let decoded = Table::from_binary(&bytes, FORMAT).expect("decode partition table");
    assert_eq!(decoded, original);
    assert_eq!(
        decoded.to_binary().expect("re-encode partition table"),
        bytes
    );
    assert_eq!(
        decoded
            .entries
            .iter()
            .map(|entry| (
                entry.name().expect("a label"),
                entry.kind,
                entry.subtype,
                entry.offset,
                entry.size,
            ))
            .collect::<Vec<_>>(),
        [
            ("nvs", Kind::Data, 2, 0x9000, 0x4000),
            ("otadata", Kind::Data, 0, 0xd000, 0x2000),
            ("phy_init", Kind::Data, 1, 0xf000, 0x1000),
            ("ota_0", Kind::App, 0x10, 0x10000, 0x100000),
        ]
    );
    let flags = decoded.entries.first().expect("NVS entry").flags;
    assert!(flags.encrypted());
    assert!(flags.readonly());
}

#[test]
fn binary_round_trip_retains_unknown_flag_bits_and_label_padding() {
    let mut table = table();
    let entry = table.entries.first_mut().expect("NVS entry");
    entry.flags = Flags::from_bytes([3, 0x42, 0x13, 0x80]);
    entry.label = *b"nvs\0padding-kept";
    let bytes = table.to_binary().expect("encode opaque fields");
    let decoded = Table::from_binary(&bytes, FORMAT).expect("decode opaque fields");
    assert_eq!(decoded, table);
    assert_eq!(decoded.to_binary().expect("preserve opaque fields"), bytes);
}

#[test]
fn every_application_subtype_round_trips() {
    for subtype in std::iter::once(0).chain(0x10..0x20).chain([0x20, 0xff]) {
        let original = Table {
            entries: vec![entry(Kind::App, subtype, 0x10000, 0x100000, b"app")],
            format: FORMAT,
        };
        assert_eq!(
            Table::from_binary(&original.to_binary().expect("encode app subtype"), FORMAT)
                .expect("decode app subtype"),
            original
        );
    }
}

#[test]
fn invalid_magic_and_unknown_type_are_typed_refusals() {
    let valid = table().to_binary().expect("valid table");
    let mut bad_magic = valid.clone();
    bad_magic[0] = 0;
    assert!(matches!(
        Table::from_binary(&bad_magic, FORMAT),
        Err(Error::Magic(_))
    ));
    let mut bad_type = valid;
    bad_type[2] = 0x7f;
    assert!(matches!(
        Table::from_binary(&bad_type, FORMAT),
        Err(Error::UnknownType(_))
    ));
}

#[test]
fn both_partition_and_md5_corruption_are_refused() {
    let table = table();
    let valid = table.to_binary().expect("valid table");
    for offset in [4, table.entries.len() * RECORD_BYTES + 16] {
        let mut corrupt = valid.clone();
        corrupt[offset] ^= 1;
        assert!(matches!(
            Table::from_binary(&corrupt, FORMAT),
            Err(Error::Md5Mismatch)
        ));
    }
    let mut bad_prefix = valid;
    bad_prefix[table.entries.len() * RECORD_BYTES + 2] = 0;
    assert!(matches!(
        Table::from_binary(&bad_prefix, FORMAT),
        Err(Error::Md5Record)
    ));
}

#[test]
fn end_address_overflows_are_typed_refusals() {
    let mut input = table();
    let last = input.entries.last_mut().expect("app entry");
    last.offset = 0xffff0000;
    last.size = 0x10000;
    let mut bytes = table().to_binary().expect("valid table");
    // Overflow is rejected while reading the binary, independently of its MD5.
    bytes[4..8].copy_from_slice(&0xfffff000_u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&0x1000_u32.to_le_bytes());
    let digest_offset = table().entries.len() * RECORD_BYTES;
    let digest = Md5::digest(&bytes[..digest_offset]);
    bytes[digest_offset + 16..digest_offset + RECORD_BYTES].copy_from_slice(&digest);
    assert!(matches!(
        Table::from_binary(&bytes, FORMAT),
        Err(Error::Overflow)
    ));
    assert!(matches!(input.to_binary(), Err(Error::Overflow)));
}

#[test]
fn lengths_termination_and_trailing_data_are_checked() {
    let valid = table().to_binary().expect("valid table");
    let end_offset = (table().entries.len() + 1) * RECORD_BYTES;
    for length in 0..valid.len() {
        let result = Table::from_binary(&valid[..length], FORMAT);
        if length <= end_offset || length % RECORD_BYTES != 0 {
            assert!(result.is_err(), "truncated length {length}");
        } else {
            result.expect("shorter erased padding is valid");
        }
    }
    assert!(matches!(
        Table::from_binary(&vec![0xff; TABLE_BYTES + RECORD_BYTES], FORMAT),
        Err(Error::Length(_))
    ));
    let mut trailing = valid;
    trailing[TABLE_BYTES - 1] = 0;
    assert!(matches!(
        Table::from_binary(&trailing, FORMAT),
        Err(Error::TrailingData)
    ));
    assert!(matches!(
        Table::from_binary(&[0xff; RECORD_BYTES], FORMAT),
        Err(Error::Empty)
    ));
}

#[test]
fn the_format_accepts_an_explicitly_checksum_free_table() {
    let table = table();
    let mut bytes = table.to_binary().expect("valid table");
    bytes[table.entries.len() * RECORD_BYTES..].fill(0xff);
    assert_eq!(
        Table::from_binary(&bytes, FORMAT).expect("MD5 is optional in ESP-IDF"),
        table
    );
}

#[test]
fn duplicate_md5_or_a_partition_after_md5_is_refused() {
    let table = table();
    let mut bytes = table.to_binary().expect("valid table");
    let md5_offset = table.entries.len() * RECORD_BYTES;
    let next = md5_offset + RECORD_BYTES;
    bytes.copy_within(md5_offset..next, next);
    assert!(matches!(
        Table::from_binary(&bytes, FORMAT),
        Err(Error::Md5Record)
    ));
    bytes.copy_within(..RECORD_BYTES, next);
    assert!(matches!(
        Table::from_binary(&bytes, FORMAT),
        Err(Error::Md5Record)
    ));
}

#[test]
fn table_capacity_leaves_room_for_md5_and_the_end_marker() {
    let full = Table {
        entries: (0..MAX_PARTITIONS)
            .map(|index| {
                let name = format!("p{index}");
                entry(
                    Kind::Data,
                    0x80,
                    0x9000 + index as u32 * 4096,
                    4096,
                    name.as_bytes(),
                )
            })
            .collect(),
        format: FORMAT,
    };
    assert_eq!(
        Table::from_binary(&full.to_binary().expect("maximum table fits"), FORMAT)
            .expect("maximum table decodes"),
        full
    );
    let mut oversized = Table {
        entries: full.entries.clone(),
        format: FORMAT,
    };
    oversized
        .entries
        .push(entry(Kind::Data, 0x80, 0x100000, 4096, b"extra"));
    assert!(matches!(oversized.to_binary(), Err(Error::TooMany)));
    // The facts take a table of more rows than a binary table holds; its
    // records are refused.
    let rows = (0..MAX_PARTITIONS - 1)
        .map(|index| format!("p{index},data,0x80,{},4096\n", 0x20000 + index * 4096))
        .collect::<String>();
    let facts = PartitionTable::of(
        "table.csv",
        &format!("otadata,data,ota,0x9000,8K\nota_0,app,ota_0,0x10000,64K\n{rows}"),
        16 << 20,
        FORMAT,
    )
    .expect("rows the facts take");
    assert!(matches!(Table::of(&facts, FORMAT), Err(Error::TooMany)));
}

#[test]
fn invalid_binary_labels_are_refused_without_panicking() {
    let mut invalid = table();
    invalid.entries.first_mut().expect("NVS entry").label = [0xff; 16];
    assert!(matches!(invalid.to_binary(), Err(Error::Label)));
    let mut bytes = table().to_binary().expect("valid table");
    bytes[12] = 0xff;
    let digest_offset = table().entries.len() * RECORD_BYTES;
    let digest = Md5::digest(&bytes[..digest_offset]);
    bytes[digest_offset + 16..digest_offset + RECORD_BYTES].copy_from_slice(&digest);
    assert!(matches!(
        Table::from_binary(&bytes, FORMAT),
        Err(Error::Label)
    ));
    let original = Table {
        entries: vec![entry(Kind::Data, 0xff, 0x9000, 0x1000, b"abcdefghijklmnop")],
        format: FORMAT,
    };
    assert_eq!(
        Table::from_binary(&original.to_binary().expect("encode full label"), FORMAT)
            .expect("decode full label"),
        original
    );
}
