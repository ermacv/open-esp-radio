use super::*;
use object::write::{Object, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};
use oer_tools_analysis_blobray_domain::MmioFunction;
use oer_tools_analysis_blobray_domain::MmioFunctionState::{Analyzed, Blocked};
use oer_tools_analysis_function_identity::correspond::Evidence;
use oer_tools_analysis_riscv_model::{
    ArtifactId, ObjectId, ObjectLocation, SymbolId, SymbolTableKind,
};

const RET: u32 = 0x0000_8067;
const BUDGET: Budget = Budget {
    timeout_secs: 60,
    working_memory_mib: 64,
    max_work_units: 1_000_000_000,
};
/// `lui a5, 0x20000; li a4, VALUE; sw a4, 0(a5); ret`.
fn store(value: u32) -> [u32; 4] {
    [0x2000_07b7, (value << 20) | 0x0000_0713, 0x00e7_a023, RET]
}

/// A relocatable object of the global functions `(name, code)`.
fn object(functions: &[(&str, &[u32])]) -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    for (name, code) in functions {
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let offset = object.append_section_data(text, &bytes, 4);
        object.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: offset,
            size: bytes.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
    }
    object.write().unwrap()
}

fn input(id: &str, bytes: Vec<u8>) -> Input {
    Input {
        id: id.to_owned(),
        bytes,
    }
}

#[test]
fn copies_that_store_other_bits_differ_and_equal_ones_show_no_difference() {
    let rom = object(&[("f", &store(1)), ("g", &store(2)), ("rom_only", &store(5))]);
    let library = object(&[("f", &store(3)), ("g", &store(2))]);
    let cited = BTreeMap::from([("f".to_owned(), vec!["lib[]::f".to_owned()])]);
    let report = compare(
        "chip",
        &[input("rom", rom)],
        &[input("lib", library)],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &cited,
        &BUDGET,
    )
    .unwrap();
    let verdicts: Vec<_> = report
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.verdict, f.compared.as_str()))
        .collect();
    // A function only one side defines is no pair of copies.
    assert_eq!(
        verdicts,
        [
            ("f", Verdict::Differs, "archives"),
            ("g", Verdict::NoDifferenceSeen, "archives")
        ]
    );
    let f = &report.functions[0];
    assert_eq!(f.rom, "rom[]::f");
    assert_eq!(f.libraries, ["lib[]::f"]);
    assert_eq!(f.cited, ["lib[]::f"]);
    assert_eq!((f.rom_only.len(), f.library_only.len()), (1, 1));
    assert!(human(&report).contains("f Differs rom[]::f via archives, cited lib[]::f"));
}

#[test]
fn read_selection_compares_flow_instead_of_and_or_shift_instructions() {
    // lui a5,0x20000; lw a0,0(a5); select low byte; ret.
    let masked = [0x2000_07b7, 0x0007_a503, 0x0ff5_7513, RET];
    let shifted = [0x2000_07b7, 0x0007_a503, 0x0185_1513, 0x0185_5513, RET];
    let fewer_bits = [0x2000_07b7, 0x0007_a503, 0x07f5_7513, RET];
    for (other, expected) in [
        (shifted.as_slice(), Verdict::NoDifferenceSeen),
        (fewer_bits.as_slice(), Verdict::ReadsDiffer),
    ] {
        let report = compare(
            "chip",
            &[input("rom", object(&[("read", &masked)]))],
            &[input("lib", object(&[("read", other)]))],
            &[],
            &[ImageRegion {
                start: 0x2000_0000,
                length: 0x1000,
            }],
            &[],
            &BTreeMap::new(),
            &BUDGET,
        )
        .unwrap();
        assert_eq!(report.functions.len(), 1);
        let function = &report.functions[0];
        assert_eq!(function.verdict, expected, "{function:?}");
        assert_eq!(function.complete, [true, true]);
        if expected == Verdict::ReadsDiffer {
            assert_eq!(function.rom_only[0].reads.as_ref().unwrap().used, 0xff);
            assert_eq!(function.library_only[0].reads.as_ref().unwrap().used, 0x7f);
        }
    }
}

#[test]
fn rmw_preservation_compares_equally_after_masking_or_shifting() {
    // Keep the low byte in the same word and clear the remaining bits.
    let masked = [0x2000_07b7, 0x0007_a503, 0x0ff5_7513, 0x00a7_a023, RET];
    let shifted = [
        0x2000_07b7,
        0x0007_a503,
        0x0185_1513,
        0x0185_5513,
        0x00a7_a023,
        RET,
    ];
    let report = compare(
        "chip",
        &[input("rom", object(&[("rmw", &masked)]))],
        &[input("lib", object(&[("rmw", &shifted)]))],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    assert_eq!(report.functions[0].verdict, Verdict::NoDifferenceSeen);
    assert_eq!(report.functions[0].complete, [true, true]);
}

#[test]
fn zero_extension_and_shift_selection_compare_equally() {
    // lui a5,0x20000; lw a0,0(a5); zext.h a0,a0 / slli 16; srli 16; ret.
    let extended = [0x2000_07b7, 0x0007_a503, 0x0805_4533, RET];
    let shifted = [0x2000_07b7, 0x0007_a503, 0x0105_1513, 0x0105_5513, RET];
    let report = compare(
        "chip",
        &[input("rom", object(&[("read", &extended)]))],
        &[input("lib", object(&[("read", &shifted)]))],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    assert_eq!(report.functions[0].verdict, Verdict::NoDifferenceSeen);
    assert_eq!(report.functions[0].complete, [true, true]);
}

/// A function of a standalone ELF named `name`.
fn function(name: &str) -> MmioFunction {
    MmioFunction {
        input: 0,
        member: String::new(),
        symbol: SymbolId {
            object: ObjectId {
                artifact: ArtifactId::of_bytes(b"elf"),
                location: ObjectLocation::Standalone,
            },
            table: SymbolTableKind::Static,
            table_section: 1,
            index: 1,
        },
        name: name.to_owned(),
    }
}

fn change(state: [MmioFunctionState; 2], complete: [bool; 2], differs: bool) -> MmioFunctionChange {
    let access: MmioAccess = serde_json::from_value(serde_json::json!({
        "location": {"kind": "at", "address": 0x2000_0000u32},
        "operation": "load",
        "width": 4
    }))
    .unwrap();
    MmioFunctionChange {
        counterparts: MmioCounterparts::Pair {
            old: function("f"),
            new: function("f"),
            evidence: Evidence::SameName,
        },
        state,
        complete,
        removed: if differs { vec![access] } else { vec![] },
        added: vec![],
        unresolved: [0, 1],
    }
}

#[test]
fn a_verdict_never_claims_more_than_the_analyses_prove() {
    assert_eq!(verdict(None, None).0, Verdict::NoDifferenceSeen);
    let both = [Analyzed, Analyzed];
    // `change` differs by one load only.
    assert_eq!(
        verdict(Some(&change(both, [true, true], true)), None).0,
        Verdict::ReadsDiffer
    );
    assert_eq!(
        verdict(Some(&change(both, [true, false], true)), None).0,
        Verdict::DiffersIncomplete
    );
    assert_eq!(
        verdict(Some(&change(both, [true, true], false)), None).0,
        Verdict::UnresolvedDiffers
    );
    assert_eq!(
        verdict(
            Some(&change([Analyzed, Blocked], [true, false], false)),
            None
        )
        .0,
        Verdict::Unknown
    );
}

#[test]
fn each_rom_revision_is_compared_on_its_own() {
    // The same code in two ROM revisions and the library: compared at once,
    // the two ROM copies would double every access.
    let rom = || object(&[("g", &store(2))]);
    let report = compare(
        "chip",
        &[input("rom-rev0", rom()), input("rom-rev100", rom())],
        &[input("lib", object(&[("g", &store(2))]))],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    let verdicts: Vec<_> = report
        .functions
        .iter()
        .map(|f| (f.rom.as_str(), f.verdict))
        .collect();
    assert_eq!(
        verdicts,
        [
            ("rom-rev0[]::g", Verdict::NoDifferenceSeen),
            ("rom-rev100[]::g", Verdict::NoDifferenceSeen)
        ]
    );
}

fn store_at(address: u32, source: serde_json::Value) -> MmioAccess {
    serde_json::from_value(serde_json::json!({
        "location": {"kind": "at", "address": address},
        "operation": "store",
        "width": 4,
        "stored": [{"low": 0, "width": 32, "source": source}]
    }))
    .unwrap()
}

#[test]
fn a_store_whose_value_one_side_cannot_resolve_is_a_weak_difference() {
    let one = store_at(
        0x2000_0000,
        serde_json::json!({"kind": "constant", "value": 1}),
    );
    let three = store_at(
        0x2000_0000,
        serde_json::json!({"kind": "constant", "value": 3}),
    );
    let unknown = store_at(0x2000_0000, serde_json::json!({"kind": "unknown"}));
    let elsewhere = store_at(
        0x2000_0004,
        serde_json::json!({"kind": "constant", "value": 1}),
    );
    assert_eq!(
        writes(std::slice::from_ref(&one), &[three]),
        Verdict::Differs
    );
    assert_eq!(
        writes(std::slice::from_ref(&one), &[unknown]),
        Verdict::StoredValueUnknown
    );
    assert_eq!(writes(&[one], &[elsewhere]), Verdict::Differs);
}

#[test]
fn an_unlisted_function_a_build_blocks_or_sees_incompletely_is_no_proven_match() {
    let uncertain = |state, complete| MmioUncertainFunction {
        old: function("f"),
        new: function("f"),
        evidence: Evidence::SameName,
        state,
        complete,
    };
    assert_eq!(
        verdict(None, Some(&uncertain([Blocked, Blocked], [false, false]))),
        (Verdict::Unknown, [false, false])
    );
    assert_eq!(
        verdict(None, Some(&uncertain([Analyzed, Analyzed], [false, true]))),
        (Verdict::NoDifferenceSeen, [false, true])
    );
}

fn window() -> [ImageRegion; 1] {
    [ImageRegion {
        start: 0x2000_0000,
        length: 0x1000,
    }]
}

#[test]
fn identical_copies_in_several_libraries_are_no_write_difference() {
    let lib = || object(&[("f", &store(2))]);
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(2))]))],
        &[input("liba", lib()), input("libb", lib())],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    assert_eq!(report.functions[0].verdict, Verdict::SeveralCopies);
    assert_eq!(report.functions[0].libraries, ["liba[]::f", "libb[]::f"]);
}

/// An object Blobray does not analyze (not RV32) defining `f`.
fn foreign() -> Vec<u8> {
    let mut foreign = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let text = foreign.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    foreign.append_section_data(text, &[0xc3], 1);
    foreign.add_symbol(Symbol {
        name: b"f".to_vec(),
        value: 0,
        size: 1,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    foreign.write().unwrap()
}

#[test]
fn a_copy_in_code_the_analysis_skips_is_unknown_not_matched() {
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(2)), ("g", &store(2))]))],
        &[
            input("lib", object(&[("g", &store(2))])),
            input("foreign", foreign()),
        ],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    let verdicts: Vec<_> = report
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.verdict, f.complete))
        .collect();
    assert_eq!(
        verdicts,
        [
            ("f", Verdict::Unknown, [true, false]),
            ("g", Verdict::NoDifferenceSeen, [true, true])
        ]
    );
}

#[test]
fn several_copies_with_one_skipped_leave_that_side_incomplete() {
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(2))]))],
        &[
            input("lib", object(&[("f", &store(2))])),
            input("foreign", foreign()),
        ],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    assert_eq!(report.functions[0].verdict, Verdict::SeveralCopies);
    assert_eq!(report.functions[0].complete, [true, false]);
}

#[test]
fn copies_report_actual_limits_and_keep_repeated_comparisons_separate() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        budget: Budget,
    }
    let budget = Cli::parse_from([
        "copies",
        "--timeout-secs",
        "60",
        "--working-memory-mib",
        "64",
        "--max-work-units",
        "1000000000",
    ])
    .budget;
    let defaults = Cli::parse_from(["copies"]).budget;
    assert_eq!(
        defaults.max_work_units,
        AnalysisProfile::VendorCopies.limits().work_units
    );
    assert_eq!(
        defaults.working_memory_mib << 20,
        AnalysisProfile::VendorCopies.limits().working_memory_bytes
    );
    assert_eq!(
        defaults.timeout_secs * 1000,
        AnalysisProfile::VendorCopies.limits().timeout_ms
    );
    let bytes = object(&[("f", &store(1))]);
    let report = compare(
        "chip",
        &[input("rom-a", bytes.clone()), input("rom-b", bytes.clone())],
        &[input("lib", bytes)],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &BTreeMap::new(),
        &budget,
    )
    .unwrap();
    assert_eq!(report.analysis_resources.len(), 2);
    for (operation, rom) in report.analysis_resources.iter().zip(["rom-a", "rom-b"]) {
        assert_eq!(operation.inputs, [rom, "lib"]);
        assert_eq!(operation.resources.profile, AnalysisProfile::VendorCopies);
        assert_eq!(
            operation.resources.limits.operation,
            OperationLimits {
                work_units: budget.max_work_units,
                working_memory_bytes: 64 << 20,
                timeout_ms: 60000,
            }
        );
        assert!(operation.resources.usage.work_units > 0);
        assert!(operation.resources.usage.peak_admitted_bytes > 0);
    }
}

#[test]
fn copies_work_exhaustion_returns_an_error_without_a_report() {
    let budget = Budget {
        max_work_units: 0,
        ..BUDGET
    };
    let bytes = object(&[("f", &store(1))]);
    let error = compare(
        "chip",
        &[input("rom", bytes.clone())],
        &[input("lib", bytes)],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &BTreeMap::new(),
        &budget,
    )
    .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<oer_tools_analysis_riscv_model::Error>()
            .unwrap()
            .code,
        oer_tools_analysis_riscv_model::ErrorCode::ResourceLimited
    );
}

#[test]
fn a_mangled_name_finds_the_comparison_mmio_diff_reports_under_it() {
    // A Rust legacy name: `mmio-diff` reports it as `foo::init`.
    let name = "_ZN3foo4init17h0123456789abcdefE";
    let report = compare(
        "chip",
        &[input("rom", object(&[(name, &store(1))]))],
        &[input("lib", object(&[(name, &store(3))]))],
        &[],
        &[ImageRegion {
            start: 0x2000_0000,
            length: 0x1000,
        }],
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    assert_eq!(report.functions.len(), 1);
    assert_eq!(report.functions[0].verdict, Verdict::Differs, "{report:?}");
}

#[test]
fn several_copies_show_the_differences_of_each_copy_s_own_counterpart() {
    // Two ROM copies of `f`: one the library holds unchanged, one it holds
    // with another value. Each is compared with its own counterpart.
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(1)), ("f", &store(2))]))],
        &[input("lib", object(&[("f", &store(1)), ("f", &store(3))]))],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(function.verdict, Verdict::SeveralCopies);
    let stored = |accesses: &[MmioAccess]| -> Vec<serde_json::Value> {
        accesses
            .iter()
            .map(|access| serde_json::to_value(&access.stored).unwrap())
            .collect()
    };
    let constant = |value: u32| serde_json::json!([{"low": 0, "width": 32, "source": {"kind": "constant", "value": value}}]);
    assert_eq!(stored(&function.rom_only), [constant(2)]);
    assert_eq!(stored(&function.library_only), [constant(3)]);
}

#[test]
fn a_copy_with_no_counterpart_among_its_namesakes_is_no_comparison() {
    // Two library copies of `f`, each as like the ROM's: the comparison
    // pairs it with neither.
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(1))]))],
        &[
            input("liba", object(&[("f", &store(2))])),
            input("libb", object(&[("f", &store(3))])),
        ],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        &BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(
        (function.verdict, function.complete),
        (Verdict::SeveralCopies, [true, false])
    );
    assert!(function.rom_only.is_empty() && function.library_only.is_empty());
}
