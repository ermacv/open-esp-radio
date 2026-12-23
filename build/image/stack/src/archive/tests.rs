use super::*;
use object::write::{
    Object as Writer, Relocation as WriteRelocation, StandardSection, Symbol as WriteSymbol,
    SymbolSection,
};
use object::{
    Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind as Kind, SymbolScope,
};
/// The set the tests' objects declare unless a test names another: the one
/// their code was read by before objects declared their own.
const DECLARED: &str = "rv32imafc";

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
/// function `from` naming function `to`; it declares [`DECLARED`].
fn object(functions: &[(&str, &[u32])], calls: &[(&str, usize, &str)]) -> Vec<u8> {
    object_declaring(functions, calls, Some(DECLARED))
}

/// `Tag_RISCV_arch` `isa` in the object's build attributes, as LLVM writes
/// them.
pub(crate) fn declare(writer: &mut Writer<'_>, isa: &str) {
    let mut tags = vec![5];
    tags.extend_from_slice(isa.as_bytes());
    tags.push(0);
    let mut file = vec![1];
    file.extend_from_slice(&u32::try_from(tags.len() + 5).unwrap().to_le_bytes());
    file.extend_from_slice(&tags);
    let mut vendor = b"riscv\0".to_vec();
    vendor.extend_from_slice(&file);
    let mut data = vec![b'A'];
    data.extend_from_slice(&u32::try_from(vendor.len() + 4).unwrap().to_le_bytes());
    data.extend_from_slice(&vendor);
    let section = writer.add_section(
        Vec::new(),
        b".riscv.attributes".to_vec(),
        object::SectionKind::Other,
    );
    writer.section_mut(section).flags = object::SectionFlags::Elf {
        sh_type: object::elf::SHT_RISCV_ATTRIBUTES,
        sh_flags: object::elf::SectionFlags(0),
    };
    writer.append_section_data(section, &data, 1);
}

/// As [`object`], declaring `isa`, or none.
fn object_declaring(
    functions: &[(&str, &[u32])],
    calls: &[(&str, usize, &str)],
    isa: Option<&str>,
) -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    if let Some(isa) = isa {
        declare(&mut writer, isa);
    }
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
fn fixture() -> Vec<u8> {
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
    assert_eq!(
        caller.exits,
        [Exit::Return {
            offset: 8,
            register: Reg::RA.number(),
        }]
    );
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
    // `jr t0` is a return through the alternate link register, by the
    // sweep's definition, and no site: rule 3 decides whether it holds.
    assert!(outlined.indirect.is_empty(), "{outlined:#?}");
    assert_eq!(
        outlined.exits,
        [Exit::Return {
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
    assert_eq!(
        indirect.exits,
        [Exit::Return {
            offset: 4,
            register: Reg::RA.number(),
        }]
    );
    let tailer = function(&prebuilt, "tailer");
    assert!(tailer.indirect.is_empty(), "{tailer:#?}");
    assert_eq!(
        tailer.exits,
        [Exit::Tail {
            offset: 4,
            symbol: "caller".into(),
        }]
    );
    // A function that returns through no `t0` has no entries read.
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

#[test]
fn an_indirect_jump_is_a_site_and_an_exit_and_its_entries_are_not_read() {
    let prebuilt = read(
        &[("core".to_owned(), object(&[("jumper_out", &[JR_T1])], &[]))],
        &["jumper_out".to_owned()].into(),
    )
    .unwrap();
    let jumper = function(&prebuilt, "jumper_out");
    assert_eq!(jumper.indirect.len(), 1);
    assert_eq!(jumper.indirect[0].base, 6);
    assert_eq!(
        jumper.exits,
        [Exit::Jump {
            offset: 0,
            register: 6,
        }]
    );
    assert!(jumper.entries.is_empty());
}

#[test]
fn an_offset_outside_the_object_s_declared_set_is_unread_from_there() {
    // `mul` is M's: an object that declares the base alone cannot read the
    // second instruction.
    const MUL_A0_A0_A1: u32 = 0x02b5_0533;
    let prebuilt = read(
        &[(
            "core".to_owned(),
            object_declaring(
                &[("multiplies", &[MV_A7_A5, MUL_A0_A0_A1, RET])],
                &[],
                Some("rv32i"),
            ),
        )],
        &["multiplies".to_owned()].into(),
    )
    .unwrap();
    let read = function(&prebuilt, "multiplies");
    assert_eq!(read.undecoded, [4]);
    assert_eq!(read.instructions, 1);
}

#[test]
fn a_jump_through_another_register_is_an_indirect_site_of_the_function() {
    // `jalr zero, 0(a1)`: no return, though it links nothing at
    // displacement 0.
    const JUMP_A1: u32 = 0x0005_8067;
    let prebuilt = read(
        &[(
            "core".to_owned(),
            object(&[("through_a1", &[JUMP_A1])], &[]),
        )],
        &["through_a1".to_owned()].into(),
    )
    .unwrap();
    let read = function(&prebuilt, "through_a1");
    assert_eq!(read.indirect.len(), 1);
    assert_eq!(read.indirect[0].base, Reg::A1.number());
    assert_eq!(
        read.exits,
        [Exit::Jump {
            offset: 0,
            register: Reg::A1.number(),
        }]
    );
}

#[test]
fn a_linked_executable_is_no_prebuilt_code() {
    // Its addresses are no places in sections: read as one, its functions
    // would lie at the wrong offsets. Refused, alone and in an archive.
    let mut image = fixture();
    image[16..18].copy_from_slice(&2u16.to_le_bytes());
    let wanted = ["outlined".to_owned()].into_iter().collect();
    let refusal = |bytes: Vec<u8>| {
        read(&[("core".to_owned(), bytes)], &wanted)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    assert!(refusal(image.clone()).contains("a linked executable"));
    let mut archive = b"!<arch>\n".to_vec();
    archive.extend(
        format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            "image.o/",
            0,
            0,
            0,
            644,
            image.len()
        )
        .as_bytes(),
    );
    archive.extend(&image);
    if image.len() % 2 == 1 {
        archive.push(b'\n');
    }
    assert!(refusal(archive).contains("no relocatable object"));
    // The relocatable fixture, alone or not, is read.
    assert!(read(&[("core".to_owned(), fixture())], &wanted).is_ok());
}

#[test]
fn an_object_that_declares_no_set_has_no_instruction_read() {
    let prebuilt = read(
        &[(
            "core".to_owned(),
            object_declaring(&[("undeclared", &[MV_A7_A5, RET])], &[], None),
        )],
        &["undeclared".to_owned()].into(),
    )
    .unwrap();
    let read = function(&prebuilt, "undeclared");
    assert_eq!(read.undecoded, [0]);
    assert_eq!(read.instructions, 0);
}

#[test]
fn a_relocation_is_a_call_a_transfer_or_an_address_by_its_role() {
    use oer_analysis_riscv_program::rv32;
    for r_type in [rv32::R_RISCV_CALL.0, rv32::R_RISCV_CALL_PLT.0] {
        assert!(is_call(r_type) && is_transfer(r_type) && !is_address(r_type));
    }
    for r_type in [
        rv32::R_RISCV_JAL.0,
        rv32::R_RISCV_RVC_JUMP.0,
        rv32::R_RISCV_BRANCH.0,
        rv32::R_RISCV_RVC_BRANCH.0,
    ] {
        assert!(!is_call(r_type) && is_transfer(r_type) && !is_address(r_type));
    }
    for r_type in [
        rv32::R_RISCV_HI20.0,
        rv32::R_RISCV_PCREL_HI20.0,
        rv32::R_RISCV_32.0,
    ] {
        assert!(!is_transfer(r_type) && is_address(r_type));
    }
    // The low parts complete an address; they do not make one.
    for r_type in [
        rv32::R_RISCV_LO12_I.0,
        rv32::R_RISCV_PCREL_LO12_I.0,
        rv32::R_RISCV_RELAX.0,
        rv32::R_RISCV_NONE.0,
    ] {
        assert!(!is_transfer(r_type) && !is_address(r_type));
    }
}

/// A constant of an object: its words, where it holds the function's address
/// and where the address of a value, if it does.
struct Constant {
    words: [u32; 4],
    function: u64,
    value: Option<u64>,
}

const fn constant(words: [u32; 4], function: u64) -> Constant {
    Constant {
        words,
        function,
        value: None,
    }
}

/// An object with one function, `name`, whose address each constant of
/// `data` holds, by its name.
fn holding(name: &str, data: &[Constant]) -> Vec<u8> {
    holding_by(name, data, false)
}

/// As [`holding`]; `by_section`, through the section's symbol.
fn holding_by(name: &str, data: &[Constant], by_section: bool) -> Vec<u8> {
    let mut writer = Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    declare(&mut writer, DECLARED);
    let text = writer.section_id(StandardSection::Text);
    writer.append_section_data(text, &RET.to_le_bytes(), 2);
    let symbol = writer.add_symbol(WriteSymbol {
        name: name.as_bytes().to_vec(),
        value: 0,
        size: 4,
        kind: Kind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    let symbol = if by_section {
        writer.section_symbol(text)
    } else {
        symbol
    };
    let value = writer.add_symbol(WriteSymbol {
        name: b"value".to_vec(),
        value: 0,
        size: 4,
        kind: Kind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    });
    for (at, constant) in data.iter().enumerate() {
        let section = writer.add_section(
            Vec::new(),
            format!(".rodata..Lanon.{at}").into_bytes(),
            object::SectionKind::ReadOnlyData,
        );
        let bytes: Vec<u8> = constant
            .words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        writer.append_section_data(section, &bytes, 4);
        let named = [(symbol, Some(constant.function)), (value, constant.value)];
        for (symbol, offset) in named {
            let Some(offset) = offset else { continue };
            let relocation = WriteRelocation {
                offset,
                symbol,
                addend: 0,
                flags: object::RelocationFlags::Elf {
                    r_type: object::elf::R_RISCV_32,
                },
            };
            writer.add_relocation(section, relocation).unwrap();
        }
    }
    writer.write().unwrap()
}

const WRITE_STR: &str =
    "_RNvXs0_NtNtCsfv0K07ebYPb_4core3fmt8buildersNtB5_10PadAdapterNtB7_5Write9write_str";

fn methods_of(name: &str, data: &[Constant]) -> Vec<Method> {
    let archives = [("core".to_owned(), holding(name, data))];
    read(&archives, &BTreeSet::new()).unwrap().methods
}

#[test]
fn a_vtable_names_the_method_it_holds() {
    // No drop glue, twelve bytes aligned to four, one method.
    let vtable = || constant([0, 12, 4, 0], 12);
    let held = Method {
        symbol: WRITE_STR.to_owned(),
        method: "core::fmt::Write::write_str".to_owned(),
    };
    assert_eq!(methods_of(WRITE_STR, &[vtable()]), [held]);
    // A relocation that names the function's section holds it as well.
    let archives = [("core".to_owned(), holding_by(WRITE_STR, &[vtable()], true))];
    let methods = read(&archives, &BTreeSet::new()).unwrap().methods;
    assert_eq!(methods.len(), 1);
    // Its drop glue, a word of no vtable (no alignment there), and a value
    // beside the function that formats it have no class the symbol tells.
    let argument = Constant {
        value: Some(8),
        ..constant([0, 0, 4, 0], 12)
    };
    let word = || constant([0, 12, 3, 0], 12);
    assert_eq!(methods_of(WRITE_STR, &[constant([0, 12, 4, 0], 0)]), []);
    assert_eq!(methods_of(WRITE_STR, &[word()]), []);
    assert_eq!(methods_of(WRITE_STR, &[argument]), []);
    // Nor does a function a vtable and such a word both hold, or one that
    // implements no trait's method.
    assert_eq!(methods_of(WRITE_STR, &[vtable(), word()]), []);
    assert_eq!(methods_of("plain", &[vtable()]), []);
}

#[test]
fn a_symbol_names_the_trait_method_it_implements() {
    let fmt = "core::fmt::Debug::fmt".to_owned();
    for symbol in [
        "<&dyn core::fmt::Debug as core::fmt::Debug>::fmt",
        "<fn(u32) -> bool as core::fmt::Debug>::fmt",
        "<<a::B as c::D>::E as core::fmt::Debug>::fmt",
    ] {
        assert_eq!(trait_method(symbol), Some(fmt.clone()), "{symbol}");
    }
    assert_eq!(
        trait_method("<a::B as core::convert::From<c::D<u8>>>::from"),
        Some("core::convert::From::from".to_owned())
    );
    for symbol in [
        "core::fmt::write",
        "<core::fmt::Formatter>::pad",
        "<a::B as c::D>::f::{closure#0}",
        "<a::B as c::D>",
    ] {
        assert_eq!(trait_method(symbol), None, "{symbol}");
    }
}
