//! `--pointer-chains` and `--analyze-named` through the command line, on one
//! relocatable object built here.
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        clippy::indexing_slicing,
        reason = "test code: the helpers outside `#[test]` functions may panic"
    )
)]
use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
    write::{Object, Relocation, Symbol, SymbolSection},
};
use serde_json::Value;
use std::process::Command;

/// `through_pointer` reads the field at 212 of the pointer stored in `ptr`;
/// `reader` and `other` each read one absolute word.
fn fixture() -> Vec<u8> {
    let functions: [(&[u8], &[u32]); 3] = [
        (
            b"through_pointer",
            &[
                0x0000_07b7, // lui a5, %hi(ptr)
                0x0007_a783, // lw a5, %lo(ptr)(a5)
                0x0d47_a503, // lw a0, 212(a5)
                0x0000_8067, // ret
            ],
        ),
        (
            b"reader",
            &[
                0x2010_47b7, // lui a5, 0x20104
                0x0007_a503, // lw a0, 0(a5)
                0x0000_8067, // ret
            ],
        ),
        (
            b"other",
            &[
                0x2010_57b7, // lui a5, 0x20105
                0x0047_a503, // lw a0, 4(a5)
                0x0000_8067, // ret
            ],
        ),
    ];
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let data = object.add_section(Vec::new(), b".data.ptr".to_vec(), SectionKind::Data);
    object.append_section_data(data, &[0; 4], 4);
    let ptr = object.add_symbol(Symbol {
        name: b"ptr".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(data),
        flags: SymbolFlags::None,
    });
    for (name, code) in functions {
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
        let at = object.append_section_data(text, &bytes, 4);
        object.add_symbol(Symbol {
            name: name.to_vec(),
            value: at,
            size: bytes.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
    }
    for (offset, r_type) in [
        (0, object::elf::R_RISCV_HI20),
        (4, object::elf::R_RISCV_LO12_I),
    ] {
        object
            .add_relocation(
                text,
                Relocation {
                    offset,
                    symbol: ptr,
                    addend: 0,
                    flags: RelocationFlags::Elf { r_type },
                },
            )
            .expect("pointer relocation");
    }
    object.write().expect("fixture ELF")
}

fn blobray(arguments: &[&str]) -> std::process::Output {
    let temp = tempfile::tempdir().expect("temporary directory");
    let path = temp.path().join("fixture.o");
    std::fs::write(&path, fixture()).expect("fixture");
    let input = format!("fixture={}", path.display());
    let mut command = Command::new(env!("CARGO_BIN_EXE_blobray"));
    command.args(["--format", "json"]);
    let (name, rest) = arguments.split_first().expect("a command");
    command.args([name, "--input", input.as_str()]).args(rest);
    command.output().expect("blobray runs")
}

fn document(arguments: &[&str]) -> Value {
    let output = blobray(arguments);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON document")
}

fn fields(document: &Value) -> Vec<(String, Value, Value)> {
    document["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .flat_map(|function| {
            let name = function["function"]["name"].to_string();
            function["accesses"]
                .as_array()
                .expect("accesses")
                .iter()
                .map(move |access| (name.clone(), access["root"].clone(), access["path"].clone()))
        })
        .collect()
}

#[test]
fn a_field_behind_a_pointer_loaded_from_a_named_word_needs_pointer_chains() {
    let without = document(&["field-accesses", "--offset", "212"]);
    assert_eq!(fields(&without), []);
    assert!(without.get("pointer_chains").is_none());

    let with = document(&["field-accesses", "--offset", "212", "--pointer-chains"]);
    let found = fields(&with);
    assert_eq!(found.len(), 1, "{found:?}");
    let (_, root, path) = &found[0];
    assert_eq!(root["kind"], "symbol");
    assert_eq!(root["name"], "ptr");
    assert_eq!(path, &serde_json::json!([0, 212]));
    assert_eq!(with["pointer_chains"], true);
}

fn observed_functions(document: &Value) -> Vec<String> {
    let mut names: Vec<String> = document["records"]
        .as_array()
        .expect("records")
        .iter()
        .filter(|record| record["kind"] == "observation")
        .map(|record| record["function"]["name"].to_string())
        .collect();
    names.dedup();
    names
}

#[test]
fn a_named_analysis_analyzes_the_named_function_alone() {
    let filtered = document(&["register-accesses", "--function", "reader"]);
    let named = document(&[
        "register-accesses",
        "--function",
        "reader",
        "--analyze-named",
    ]);
    assert_eq!(observed_functions(&filtered), ["\"reader\""]);
    assert_eq!(observed_functions(&named), ["\"reader\""]);
    assert_eq!(filtered["summary"]["functions"], 3);
    assert_eq!(named["summary"]["functions"], 1);
    assert!(filtered.get("analyzed_functions").is_none());
    assert_eq!(named["analyzed_functions"], serde_json::json!(["reader"]));
    let addresses = |document: &Value| -> Vec<Value> {
        document["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| record["address"].clone())
            .collect()
    };
    assert_eq!(addresses(&named), [serde_json::json!(0x2010_4000)]);
    assert_eq!(addresses(&filtered), addresses(&named));
}

#[test]
fn a_named_analysis_without_a_name_is_refused() {
    let output = blobray(&["register-accesses", "--analyze-named"]);
    assert_eq!(output.status.code(), Some(2));
}

fn help(command: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_blobray"))
        .args([command, "--help"])
        .output()
        .expect("blobray runs");
    assert!(output.status.success());
    String::from_utf8(output.stdout).expect("help text")
}

#[test]
fn only_a_command_that_follows_pointers_offers_pointer_chains() {
    for command in [
        "register-accesses",
        "function-records",
        "field-accesses",
        "callers",
        "call-arguments",
        "mmio-diff",
    ] {
        assert!(help(command).contains("--pointer-chains"), "{command}");
    }
    for command in ["symbols", "strings"] {
        assert!(!help(command).contains("--pointer-chains"), "{command}");
    }
    assert!(help("register-accesses").contains("--analyze-named"));
}
