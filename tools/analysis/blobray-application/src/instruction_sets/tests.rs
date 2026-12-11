use super::*;
use object::write::{Object, Symbol, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolScope};

/// `addi a0, a0, 1`.
const ADDI: u32 = 0x0015_0513;
/// `mul a0, a1, a2` (M).
const MUL: u32 = 0x02c5_8533;
/// `fcvt.s.w fa0, a0` (F).
const FCVT: u32 = 0xd005_7553;
/// A custom-0 opcode no extension of the decoder defines.
const CUSTOM: u32 = 0x0000_000b;
/// `ret`.
const RET: u32 = 0x0000_8067;

/// The bytes of a `.riscv.attributes` section declaring `isa`
/// (`Tag_RISCV_arch`), as LLVM writes it.
fn attributes(isa: &str) -> Vec<u8> {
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
    data
}

/// An RV32 object whose one function `f` is `words`, declaring `isa`, or
/// none.
fn object(words: &[u32], isa: Option<&str>) -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    object.append_section_data(text, &code, 4);
    object.add_symbol(Symbol {
        name: b"f".to_vec(),
        value: 0,
        size: code.len() as u64,
        kind: object::SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    if let Some(isa) = isa {
        let section = object.add_section(
            Vec::new(),
            b".riscv.attributes".to_vec(),
            SectionKind::Other,
        );
        object.section_mut(section).flags = object::SectionFlags::Elf {
            sh_type: object::elf::SHT_RISCV_ATTRIBUTES,
            sh_flags: object::elf::SectionFlags(0),
        };
        object.append_section_data(section, &attributes(isa), 1);
    }
    object.write().unwrap()
}

/// A GNU `ar` archive of `members`.
fn archive(members: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut archive = b"!<arch>\n".to_vec();
    for (name, data) in members {
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            format!("{name}/"),
            0,
            0,
            0,
            644,
            data.len()
        );
        archive.extend_from_slice(header.as_bytes());
        archive.extend_from_slice(data);
        if data.len() % 2 == 1 {
            archive.push(b'\n');
        }
    }
    archive
}

fn sets(bytes: Vec<u8>, undeclared: Undeclared) -> Result<Vec<InputSets>> {
    instruction_sets(
        &[Executable::reading(bytes, undeclared)],
        &mut Work::new(u64::MAX),
    )
}

/// The one file of the one input.
fn one(bytes: Vec<u8>, undeclared: Undeclared) -> FileSets {
    let mut inputs = sets(bytes, undeclared).unwrap();
    assert_eq!(inputs.len(), 1);
    let mut files = inputs.remove(0).files;
    assert_eq!(files.len(), 1);
    files.remove(0)
}

fn fcvt_at(address: u64) -> Outside {
    Outside {
        function: "f".into(),
        address,
        encoding: FCVT,
        length: 4,
        needs: Needs::Extensions {
            names: vec!["f".into()],
        },
    }
}

#[test]
fn an_encoding_outside_the_declared_set_is_named_with_its_place_and_function() {
    let file = one(
        object(&[ADDI, MUL, FCVT, RET], Some("rv32imc")),
        Undeclared::Refused,
    );
    assert_eq!(file.member, None);
    assert_eq!(file.declared.as_deref(), Some("rv32imc"));
    assert_eq!(file.not_decoded, Vec::<String>::new());
    assert_eq!(file.outside, [fcvt_at(8)]);
}

#[test]
fn a_file_that_declares_the_extension_has_none_outside() {
    let file = one(
        object(&[ADDI, MUL, FCVT, RET], Some("rv32imafc")),
        Undeclared::Refused,
    );
    assert_eq!(file.outside, []);
}

#[test]
fn an_undeclared_file_is_refused_or_read_as_the_caller_names() {
    let error = sets(object(&[ADDI, RET], None), Undeclared::Refused).unwrap_err();
    assert_eq!(error.code, ErrorCode::Incompatible);
    assert!(error.message.contains("--isa"), "{error}");
    let file = one(
        object(&[ADDI, FCVT, RET], None),
        crate::sets::undeclared(Some("rv32imc")).unwrap(),
    );
    assert_eq!(file.declared, None);
    assert_eq!(file.outside, [fcvt_at(4)]);
}

#[test]
fn a_declared_file_is_read_by_its_own_set_whatever_the_caller_names() {
    let file = one(
        object(&[FCVT, RET], Some("rv32imafc")),
        crate::sets::undeclared(Some("rv32imc")).unwrap(),
    );
    assert_eq!(file.outside, []);
}

#[test]
fn each_archive_member_is_read_by_its_own_declaration() {
    let input = archive(&[
        ("float.o", object(&[FCVT, RET], Some("rv32imafc"))),
        ("plain.o", object(&[FCVT, RET], Some("rv32imc"))),
    ]);
    let inputs = sets(input, Undeclared::Refused).unwrap();
    let files = &inputs[0].files;
    assert_eq!(
        files
            .iter()
            .map(|file| (file.member.as_deref(), file.outside.clone()))
            .collect::<Vec<_>>(),
        [
            (Some("float.o"), Vec::new()),
            (Some("plain.o"), vec![fcvt_at(0)]),
        ]
    );
}

#[test]
fn an_encoding_no_extension_defines_is_undefined() {
    let file = one(object(&[CUSTOM, RET], Some("rv32imc")), Undeclared::Refused);
    assert_eq!(
        file.outside,
        [Outside {
            function: "f".into(),
            address: 0,
            encoding: CUSTOM,
            length: 4,
            needs: Needs::Undefined,
        }]
    );
}

#[test]
fn the_declared_names_the_decoder_does_not_decode_are_listed() {
    let file = one(object(&[RET], Some("rv32imc_zcmt1p0")), Undeclared::Refused);
    assert_eq!(file.not_decoded, ["zcmt"]);
}

#[test]
fn two_undeclared_inputs_are_each_read_by_their_own_set_in_one_run() {
    let float = [ADDI, FCVT, RET];
    let inputs = instruction_sets(
        &[
            Executable::reading(
                object(&float, None),
                crate::sets::undeclared(Some("rv32imc")).unwrap(),
            ),
            Executable::reading(
                object(&float, None),
                crate::sets::undeclared(Some("rv32imfc")).unwrap(),
            ),
            Executable::new(object(&float, Some("rv32imafc"))),
        ],
        &mut Work::new(u64::MAX),
    )
    .unwrap();
    let outside: Vec<_> = inputs
        .iter()
        .map(|input| (input.input, input.files[0].outside.clone()))
        .collect();
    assert_eq!(outside, [(0, vec![fcvt_at(4)]), (1, vec![]), (2, vec![])]);
}

#[test]
fn an_undeclared_input_beside_one_read_as_a_set_is_refused_naming_it() {
    let error = instruction_sets(
        &[
            Executable::reading(
                object(&[ADDI, RET], None),
                crate::sets::undeclared(Some("rv32imc")).unwrap(),
            ),
            Executable::new(object(&[ADDI, RET], None)),
        ],
        &mut Work::new(u64::MAX),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Incompatible);
    assert!(
        error
            .message
            .starts_with("input 1 declares no architecture"),
        "{error}"
    );
}
