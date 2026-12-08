use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{
    Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind as Kind, SymbolScope,
};

const MV_A7_A5: u32 = 0x0007_8893;
const JR_T0: u32 = 0x0002_8067;
const AUIPC_T0: u32 = 0x0000_0297;
const JALR_T0_T0: u32 = 0x0002_82e7;
const RET: u32 = 0x0000_8067;
const JALR_RA_A5: u32 = 0x0007_80e7;
const AUIPC_T1: u32 = 0x0000_0317;
const JR_T1: u32 = 0x0003_0067;
const LI_T0_1: u32 = 0x0010_0293;

/// A relocatable RV32 object whose `.text` holds `functions` in order, each
/// `(name, words)`, and `calls`: a `R_RISCV_CALL_PLT` at word `word` of
/// function `from` naming function `to`.
fn object(functions: &[(&str, &[u32])], calls: &[(&str, usize, &str)]) -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = writer.section_id(StandardSection::Text);
    let mut ids = BTreeMap::new();
    let mut starts = BTreeMap::new();
    let mut offset = 0u64;
    for (name, words) in functions {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        writer.append_section_data(text, &code, 2);
        let size = code.len() as u64;
        let id = writer.add_symbol(WriteSymbol {
            name: name.as_bytes().to_vec(),
            value: offset,
            size,
            kind: Kind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        ids.insert(*name, id);
        starts.insert(*name, offset);
        offset += size;
    }
    for (from, word, to) in calls {
        writer
            .add_relocation(
                text,
                WriteRelocation {
                    offset: starts[from] + 4 * *word as u64,
                    symbol: ids[to],
                    addend: 0,
                    flags: object::RelocationFlags::Elf {
                        r_type: rv32::R_RISCV_CALL_PLT,
                    },
                },
            )
            .unwrap();
    }
    writer.write().unwrap()
}

/// An object of every case the reading meets, for the fact's tests too.
pub(crate) fn fixture() -> Vec<u8> {
    object(
        &[
            ("outlined", &[MV_A7_A5, JR_T0]),
            ("caller", &[AUIPC_T0, JALR_T0_T0, RET]),
            ("indirect", &[JALR_RA_A5, RET]),
            ("tailer", &[AUIPC_T1, JR_T1]),
            ("writer", &[LI_T0_1, RET]),
            ("jumper", &[AUIPC_T1, JR_T1]),
        ],
        &[
            ("caller", 0, "outlined"),
            ("tailer", 0, "caller"),
            ("jumper", 0, "outlined"),
        ],
    )
}

fn read_of(wanted: &[&str]) -> Prebuilt {
    read(
        &[("core".to_owned(), fixture())],
        &wanted.iter().map(|name| (*name).to_owned()).collect(),
    )
    .unwrap()
}

fn function<'a>(prebuilt: &'a Prebuilt, symbol: &str) -> &'a Read {
    prebuilt
        .read
        .iter()
        .find(|read| read.symbol == symbol)
        .unwrap_or_else(|| panic!("{symbol} is read: {prebuilt:#?}"))
}

#[test]
fn an_outlined_function_is_entered_linking_t0_and_left_through_it() {
    let prebuilt = read_of(&["caller"]);
    // The caller's transfer leads the reading into the outlined function.
    let caller = function(&prebuilt, "caller");
    assert_eq!(caller.transfers, ["outlined"]);
    assert!(caller.indirect.is_empty(), "{caller:#?}");
    assert_eq!(caller.exits, [Exit::Return { offset: 8 }]);
    let outlined = function(&prebuilt, "outlined");
    // A call links `t0`; a tail call into it links nothing.
    assert_eq!(
        outlined.entries,
        [
            Entry {
                caller: "caller".into(),
                link: Reg::T0.number(),
            },
            Entry {
                caller: "jumper".into(),
                link: Reg::ZERO.number(),
            },
        ]
    );
    assert!(!outlined.writes_t0);
    // `jr t0` is an indirect site and its one exit: the rule decides.
    assert_eq!(outlined.indirect.len(), 1);
    assert_eq!(outlined.indirect[0].base, Reg::T0.number());
    assert_eq!(
        outlined.exits,
        [Exit::Jump {
            offset: 4,
            register: Reg::T0.number(),
        }]
    );
    assert_eq!(outlined.member, "");
    assert_eq!(outlined.archive, "core");
}

#[test]
fn an_indirect_call_a_tail_call_and_a_write_of_t0_are_read() {
    let prebuilt = read_of(&["indirect", "tailer", "writer"]);
    let indirect = function(&prebuilt, "indirect");
    assert_eq!(indirect.indirect.len(), 1);
    assert_eq!(indirect.indirect[0].link, Reg::RA.number());
    assert_eq!(indirect.exits, [Exit::Return { offset: 4 }]);
    let tailer = function(&prebuilt, "tailer");
    assert!(tailer.indirect.is_empty(), "{tailer:#?}");
    assert_eq!(
        tailer.exits,
        [Exit::Tail {
            offset: 4,
            symbol: "caller".into(),
        }]
    );
    // A function that leaves through no indirect jump has no entries read.
    assert!(function(&prebuilt, "caller").entries.is_empty());
    assert!(function(&prebuilt, "writer").writes_t0);
    assert!(!function(&prebuilt, "indirect").writes_t0);
}

#[test]
fn a_symbol_no_archive_defines_is_listed() {
    let prebuilt = read_of(&["caller", "absent"]);
    assert_eq!(prebuilt.missing, ["absent"]);
    assert!(prebuilt.read.iter().all(|read| read.symbol != "absent"));
}
