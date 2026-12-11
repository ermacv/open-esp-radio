//! One capture through the analyzer, Blobray callback, human renderer and JSON.
#![cfg_attr(
    test,
    expect(
        clippy::cast_sign_loss,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test code: a test may panic"
)]
use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
    write::{Object, Relocation, Symbol, SymbolSection},
};
use oer_tools_analysis_blobray_application::{
    in_process::Executable,
    library::{Assumptions, LibraryOutcome, analyze_library},
};
use oer_tools_analysis_cli::{jump_table::human, wire::NamedFunction};
use oer_tools_analysis_riscv_model::JumpDispatch;
use oer_tools_analysis_riscv_model::Work;

/// The dispatch function; `between` is a word placed between the table's
/// load and the jump.
fn object(alternative: bool, displacement: i32, between: Option<u32>) -> Vec<u8> {
    let mut code: Vec<u32> = vec![
        0x0000_0737, // lui a4, %hi(table)
        0x0007_0713, // addi a4, a4, %lo(table)
        0x0006_1663, // bnez a2, 0x14
        0x0007_0713, // keep the first table
        0x0080_006f, // j 0x18
        if alternative {
            0x00c7_0713
        } else {
            0x0007_0713
        }, // second table at +12
        0x0020_0593, // li a1, 2
        0x02a5_e263, // bltu a1, a0, 0x40
        0x0025_1513, // slli a0, a0, 2
        0x00e5_0533, // add a0, a0, a4
        0x0005_2503 | ((displacement as u32 & 0xfff) << 20), // lw a0, d(a0)
    ];
    code.extend(between);
    code.push(0x0005_0067); // jr a0
    code.resize(0x5c / 4, 0x0000_0013);
    for offset in [0x40, 0x50, 0x58] {
        code[offset / 4] = 0x0000_8067;
    }
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text.entry".to_vec(), SectionKind::Text);
    let bytes: Vec<_> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    object.append_section_data(text, &bytes, 4);
    let data = object.add_section(
        Vec::new(),
        b".rodata.table".to_vec(),
        SectionKind::ReadOnlyData,
    );
    object.append_section_data(data, &[0; 24], 4);
    let symbol = |name: &[u8], section, size, kind| Symbol {
        name: name.to_vec(),
        value: 0,
        size,
        kind,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    };
    let entry = object.add_symbol(symbol(b"entry", text, bytes.len() as u64, SymbolKind::Text));
    let table = object.add_symbol(symbol(b"table", data, 24, SymbolKind::Data));
    for (offset, kind) in [
        (0, object::elf::R_RISCV_HI20),
        (4, object::elf::R_RISCV_LO12_I),
    ] {
        object
            .add_relocation(
                text,
                Relocation {
                    offset,
                    symbol: table,
                    addend: -i64::from(displacement),
                    flags: RelocationFlags::Elf { r_type: kind },
                },
            )
            .expect("table address relocation");
    }
    for (i, target) in [0x50, 0x40, 0x50, 0x58, 0x50, 0x40].into_iter().enumerate() {
        object
            .add_relocation(
                data,
                Relocation {
                    offset: i as u64 * 4,
                    symbol: entry,
                    addend: target,
                    flags: RelocationFlags::Elf {
                        r_type: object::elf::R_RISCV_32,
                    },
                },
            )
            .expect("table entry relocation");
    }
    object.write().expect("fixture ELF")
}

/// The decoders of the files, each for the set it is read by.
struct Riscv;

impl oer_tools_analysis_blobray_application::sets::Decoders for Riscv {
    fn decoder(
        &self,
        set: oer_tools_analysis_riscv_decode::Extensions,
    ) -> Box<dyn oer_tools_analysis_riscv_model::FunctionSemantics + '_> {
        Box::new(oer_tools_analysis_riscv_lift::RiscvDecoder::new(set))
    }
}

/// The assumptions of an analysis of the synthetic objects, which declare
/// no architecture: they are read as declaring every name the decoder
/// decodes.
fn synthetic() -> Assumptions<'static> {
    let Ok(oer_tools_analysis_riscv_decode::FileSet::Declared(declared)) =
        oer_tools_analysis_riscv_decode::FileSet::read(Some(
            "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp",
        ))
    else {
        panic!("the string declares a set");
    };
    Assumptions {
        undeclared: oer_tools_analysis_blobray_application::sets::Undeclared::ReadAs(declared),
        ..Assumptions::default()
    }
}

#[test]
fn blobray_and_both_cli_formats_preserve_the_dispatch_kind() {
    for (alternative, displacement) in [(false, 0), (true, 0), (false, -8), (true, -8), (false, 8)]
    {
        let mut outcomes = Vec::new();
        analyze_library(
            &[Executable::new(object(alternative, displacement, None))],
            synthetic(),
            &Riscv,
            &mut Work::new(u64::MAX),
            &mut |outcome, _| {
                if let LibraryOutcome::Analyzed(analyzed) = outcome {
                    outcomes.push(NamedFunction::Analyzed {
                        function: analyzed.function.clone(),
                        complete: analyzed.complete(),
                        coverage: analyzed.coverage,
                        semantics: analyzed.semantics,
                        records: analyzed.records.to_vec(),
                        jump_tables: analyzed.jump_tables.to_vec(),
                    });
                } else {
                    panic!("fixture function must be analyzed");
                }
                Ok(())
            },
        )
        .expect("Blobray analysis");
        let [outcome] = &outcomes[..] else {
            panic!("one function outcome")
        };
        let NamedFunction::Analyzed {
            jump_tables,
            records,
            ..
        } = outcome
        else {
            panic!("analyzed outcome")
        };
        assert!(records.iter().any(|record| matches!(record,
            oer_tools_analysis_riscv_model::FunctionRecord::Dispatch { displacement: d, .. } if *d == displacement
        )));
        assert_eq!(oer_tools_analysis_cli::wire::FUNCTION_RECORDS_SCHEMA, 14);
        let expected = if alternative {
            JumpDispatch::TargetSet {
                site: 0x2c,
                targets: vec![0x40, 0x50, 0x58],
            }
        } else {
            JumpDispatch::Table {
                site: 0x2c,
                first_case: Some(0),
                entries: vec![0x50, 0x40, 0x50],
            }
        };
        assert_eq!(jump_tables, &[expected]);
        let text = human(&jump_tables[0]);
        let json = serde_json::to_value(outcome).expect("serialize function outcome");
        let dispatch = json["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["kind"] == "dispatch")
            .unwrap();
        assert_eq!(dispatch["displacement"], displacement);
        let mut old = dispatch.clone();
        old.as_object_mut().unwrap().remove("displacement");
        assert!(
            serde_json::from_value::<oer_tools_analysis_riscv_model::FunctionRecord>(old).is_err()
        );
        let mut ambiguous = json.clone();
        let extra = if alternative { "entries" } else { "targets" };
        ambiguous["jump_tables"][0][extra] = serde_json::json!([0x40, 0x50, 0x58]);
        assert!(
            serde_json::from_value::<NamedFunction>(ambiguous).is_err(),
            "JSON must not mix table entries with a target set"
        );
        let mut legacy = json.clone();
        legacy["jump_tables"][0]
            .as_object_mut()
            .unwrap()
            .remove("kind");
        assert!(serde_json::from_value::<NamedFunction>(legacy).is_err());
        if alternative {
            let mut mixed_case = json.clone();
            mixed_case["jump_tables"][0]["first_case"] = serde_json::json!(0);
            assert!(serde_json::from_value::<NamedFunction>(mixed_case).is_err());
            assert_eq!(text, "jump targets +2c: +40, +50, +58");
            assert_eq!(
                json["jump_tables"][0],
                serde_json::json!({
                    "kind": "target-set", "site": 0x2c, "targets": [0x40, 0x50, 0x58],
                })
            );
        } else {
            assert_eq!(text, "jump table +2c: +40 <- case 1; +50 <- cases 0, 2");
            assert_eq!(
                json["jump_tables"][0],
                serde_json::json!({
                    "kind": "table", "site": 0x2c, "first_case": 0, "entries": [0x50, 0x40, 0x50],
                })
            );
        }
        let decoded: NamedFunction = serde_json::from_value(json).expect("decode function outcome");
        let NamedFunction::Analyzed {
            jump_tables: decoded,
            ..
        } = decoded
        else {
            panic!("analyzed roundtrip")
        };
        assert_eq!(&decoded, jump_tables);
    }
}

/// The jump tables and dispatch records of the fixture with `between`.
fn dispatches(between: u32) -> (Vec<JumpDispatch>, usize) {
    let mut found = None;
    analyze_library(
        &[Executable::new(object(false, 0, Some(between)))],
        synthetic(),
        &Riscv,
        &mut Work::new(u64::MAX),
        &mut |outcome, _| {
            // A blocked function leaves `found` empty, which the caller refuses.
            let LibraryOutcome::Analyzed(analyzed) = outcome else {
                return Ok(());
            };
            let records = analyzed
                .records
                .iter()
                .filter(|record| {
                    matches!(
                        record,
                        oer_tools_analysis_riscv_model::FunctionRecord::Dispatch { .. }
                    )
                })
                .count();
            found = Some((analyzed.jump_tables.to_vec(), records));
            Ok(())
        },
    )
    .expect("Blobray analysis");
    found.expect("the fixture function is analyzed")
}

#[test]
fn a_zcmp_form_between_the_table_load_and_the_jump_proves_no_table() {
    // c.nop; c.nop: the jump reads the loaded entry, a proven table.
    let (tables, records) = dispatches(0x0001_0001);
    assert_eq!(records, 1);
    assert_eq!(
        tables,
        [JumpDispatch::Table {
            site: 0x30,
            first_case: Some(0),
            entries: vec![0x50, 0x40, 0x50],
        }]
    );
    // cm.mva01s s0, s1 (LLVM: 0xac66); c.nop: the form writes a0 after the
    // load, so the jump's target is s0's value, not the table's entry.
    let (tables, records) = dispatches(0x0001_ac66);
    assert_eq!(records, 0);
    assert!(tables.is_empty(), "{tables:?}");
}
