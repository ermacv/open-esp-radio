//! `instruction-sets`: the set each file is read by, in both formats.
use super::*;
use object::write::{Object, Symbol, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolScope};

/// An RV32 object declaring no architecture whose one function `f` is
/// `addi a0, a0, 1; fcvt.s.w fa0, a0; ret`.
fn undeclared_float() -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let code: Vec<u8> = [0x0015_0513u32, 0xd005_7553, 0x0000_8067]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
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
    object.write().unwrap()
}

#[test]
fn an_undeclared_file_is_read_as_the_isa_given_and_its_float_named() {
    let bytes = undeclared_float();
    let human = blobray(
        &[
            "instruction-sets",
            "--input",
            "phy=phy.o",
            "--isa",
            "phy=rv32imc",
        ],
        &[("phy.o", &bytes)],
    );
    assert!(
        human.success(),
        "{}",
        String::from_utf8_lossy(&human.stderr)
    );
    assert_eq!(
        String::from_utf8(human.stdout).unwrap(),
        "phy: undeclared, read as rv32imc\n  outside: 0x00000004 f: 0xd0057553 needs f\n\
         phy: census, the smallest set: --isa phy=rv32if\n  \
         given and needed by no encoding: m, c\n  \
         f: 1 encodings; first: phy::f 0x00000004 0xd0057553\n"
    );
    let json = blobray(
        &[
            "--format",
            "json",
            "instruction-sets",
            "--input",
            "phy=phy.o",
            "--isa",
            "phy=rv32imc",
        ],
        &[("phy.o", &bytes)],
    );
    assert!(json.success(), "{}", String::from_utf8_lossy(&json.stderr));
    let document: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    // The reading set is the human answer's line alone.
    assert_eq!(
        document["sets"],
        serde_json::json!([{
            "input": 0,
            "files": [{
                "member": null,
                "declared": null,
                "not_decoded": [],
                "read": {"kind": "set-and-census", "outside": [{
                    "function": "f",
                    "address": 4,
                    "encoding": 0xd005_7553u32,
                    "length": 4,
                    "needs": {"kind": "extensions", "names": ["f"]},
                }]},
            }],
            "census": {
                "smallest": "rv32if",
                "unneeded": ["m", "c"],
                "extensions": [{
                    "extension": "f",
                    "encodings": 1,
                    "first": [{
                        "member": null,
                        "function": "f",
                        "address": 4,
                        "encoding": 0xd005_7553u32,
                        "length": 4,
                    }],
                }],
                "undefined": [],
            },
        }])
    );
    assert_eq!(document["inputs"][0]["role"], "phy");
}

#[test]
fn an_undeclared_file_without_isa_is_counted() {
    let bytes = undeclared_float();
    let output = blobray(
        &["instruction-sets", "--input", "phy=phy.o"],
        &[("phy.o", &bytes)],
    );
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "phy: undeclared, counted\n\
         phy: census, the smallest set: --isa phy=rv32if\n  \
         f: 1 encodings; first: phy::f 0x00000004 0xd0057553\n"
    );
}

#[test]
fn an_analysis_of_an_undeclared_file_without_isa_names_the_census() {
    let bytes = undeclared_float();
    let output = blobray(
        &[
            "function-records",
            "--input",
            "phy=phy.o",
            "--function",
            "f",
        ],
        &[("phy.o", &bytes)],
    );
    assert!(!output.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("declares no architecture"), "{error}");
    assert!(error.contains("--isa ROLE=ISA"), "{error}");
    assert!(error.contains("`blobray instruction-sets`"), "{error}");
}

#[test]
fn a_declared_file_prints_its_declaration_and_names_the_decoder_does_not_decode() {
    let file = app::instruction_sets::FileSets {
        member: Some("m.o".into()),
        declared: Some("rv32imc_zcmt1p0".into()),
        not_decoded: vec!["zcmt".into()],
        read: app::instruction_sets::Read::Set {
            outside: vec![app::instruction_sets::Outside {
                function: "g".into(),
                address: 0x40,
                encoding: 0x000b,
                length: 2,
                needs: app::instruction_sets::Needs::Undefined,
            }],
        },
    };
    assert_eq!(
        instruction_sets_human(
            "lib",
            &app::sets::undeclared(Some("rv32imc")).unwrap(),
            &file
        ),
        "lib[m.o]: declared rv32imc_zcmt1p0\n  not decoded: zcmt\n  outside: 0x00000040 g: 0x000b undefined\n"
    );
}

#[test]
fn two_undeclared_inputs_are_read_by_their_own_sets_in_one_run() {
    let bytes = undeclared_float();
    let output = blobray(
        &[
            "instruction-sets",
            "--input",
            "phy=phy.o",
            "--input",
            "ble=ble.o",
            "--isa",
            "phy=rv32imc",
            "--isa",
            "ble=rv32imfc",
        ],
        &[("phy.o", &bytes), ("ble.o", &bytes)],
    );
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "phy: undeclared, read as rv32imc\n  outside: 0x00000004 f: 0xd0057553 needs f\n\
         phy: census, the smallest set: --isa phy=rv32if\n  \
         given and needed by no encoding: m, c\n  \
         f: 1 encodings; first: phy::f 0x00000004 0xd0057553\n\
         ble: undeclared, read as rv32imfc\n\
         ble: census, the smallest set: --isa ble=rv32if\n  \
         given and needed by no encoding: m, c\n  \
         f: 1 encodings; first: ble::f 0x00000004 0xd0057553\n"
    );
}

#[test]
fn an_isa_is_refused_for_a_role_no_input_has_or_named_twice() {
    let bytes = undeclared_float();
    for (isa, expected) in [
        (["phy=rv32imc", "pyh=rv32imc"], "no input has the role pyh"),
        (["phy=rv32imc", "phy=rv32imfc"], "--isa names phy twice"),
    ] {
        let output = blobray(
            &[
                "instruction-sets",
                "--input",
                "phy=phy.o",
                "--isa",
                isa[0],
                "--isa",
                isa[1],
            ],
            &[("phy.o", &bytes)],
        );
        assert!(!output.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn a_binding_that_names_a_set_reads_its_input_by_it() {
    let bytes = undeclared_float();
    let output = blobray_bound(
        &["instruction-sets", "--input", "phy=phy.o"],
        &[("phy.o", &bytes)],
        &[("phy", "rv32imc")],
    );
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "phy: undeclared, read as rv32imc\n  outside: 0x00000004 f: 0xd0057553 needs f\n\
         phy: census, the smallest set: --isa phy=rv32if\n  \
         given and needed by no encoding: m, c\n  \
         f: 1 encodings; first: phy::f 0x00000004 0xd0057553\n"
    );
    // The same string given again is the same reading.
    let again = blobray_bound(
        &[
            "instruction-sets",
            "--input",
            "phy=phy.o",
            "--isa",
            "phy=rv32imc",
        ],
        &[("phy.o", &bytes)],
        &[("phy", "rv32imc")],
    );
    assert!(
        again.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn an_isa_other_than_the_binding_s_is_refused_naming_both() {
    let bytes = undeclared_float();
    let output = blobray_bound(
        &[
            "instruction-sets",
            "--input",
            "phy=phy.o",
            "--isa",
            "phy=rv32imfc",
        ],
        &[("phy.o", &bytes)],
        &[("phy", "rv32imc")],
    );
    assert!(!output.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("--isa phy=rv32imfc"), "{error}");
    assert!(error.contains("binding reads it as rv32imc"), "{error}");
}
