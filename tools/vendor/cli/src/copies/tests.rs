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
/// The synthetic objects declare no architecture: they are read as
/// declaring every name the decoder decodes.
const SYNTHETIC: Option<&str> = Some("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp");
const BUDGET: Budget = Budget {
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
        SYNTHETIC,
        BUDGET,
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
            SYNTHETIC,
            BUDGET,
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
        SYNTHETIC,
        BUDGET,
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
        SYNTHETIC,
        BUDGET,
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
        SYNTHETIC,
        BUDGET,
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
        SYNTHETIC,
        BUDGET,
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
        SYNTHETIC,
        BUDGET,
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
        SYNTHETIC,
        BUDGET,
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
    let budget = Cli::parse_from(["copies", "--max-work-units", "1000000000"]).budget;
    let defaults = Cli::parse_from(["copies"]).budget;
    assert_eq!(defaults.max_work_units, WORK_UNITS);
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
        SYNTHETIC,
        budget,
    )
    .unwrap();
    assert_eq!(report.analysis_resources.len(), 2);
    for (operation, rom) in report.analysis_resources.iter().zip(["rom-a", "rom-b"]) {
        assert_eq!(operation.inputs, [rom, "lib"]);
        assert_eq!(operation.resources.profile, PROFILE);
        assert_eq!(
            operation.resources.limits.operation,
            OperationLimits {
                work_units: budget.max_work_units,
            }
        );
        assert!(operation.resources.usage.work_units > 0);
    }
}

#[test]
fn copies_work_exhaustion_returns_an_error_without_a_report() {
    let budget = Budget { max_work_units: 0 };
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
        SYNTHETIC,
        budget,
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
        SYNTHETIC,
        BUDGET,
    )
    .unwrap();
    assert_eq!(report.functions.len(), 1);
    assert_eq!(report.functions[0].verdict, Verdict::Differs, "{report:?}");
}

/// The stored values of `accesses`, each as its JSON, sorted.
fn stored(accesses: &[MmioAccess]) -> Vec<String> {
    let mut stored: Vec<String> = accesses
        .iter()
        .map(|access| serde_json::to_value(&access.stored).unwrap().to_string())
        .collect();
    stored.sort();
    stored
}

/// The stored runs of a store of the constant `value`, as `stored` gives
/// them.
fn constant(value: u32) -> String {
    serde_json::json!([{"low": 0, "width": 32, "source": {"kind": "constant", "value": value}}])
        .to_string()
}

/// `store(value)` after eight `addi t1, t1, pad + n`: copies of one pad
/// are alike whatever value they store, copies of two pads are not.
fn padded(pad: u32, value: u32) -> Vec<u32> {
    (0..8)
        .map(|n| ((pad + n) << 20) | (6 << 15) | (6 << 7) | 0x13)
        .chain(store(value))
        .collect()
}

#[test]
fn several_copies_show_the_differences_of_each_copy_s_own_counterpart() {
    // Two ROM copies of `f` and two library copies, each library copy like
    // one ROM copy but storing the other's value. Together the copies
    // store the same values; each copy against its own counterpart does
    // not.
    let report = compare(
        "chip",
        &[input(
            "rom",
            object(&[("f", &padded(1, 1)), ("f", &padded(100, 2))]),
        )],
        &[input(
            "lib",
            object(&[("f", &padded(1, 2)), ("f", &padded(100, 1))]),
        )],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        SYNTHETIC,
        BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(function.verdict, Verdict::SeveralCopies);
    assert_eq!(stored(&function.rom_only), [constant(1), constant(2)]);
    assert_eq!(stored(&function.library_only), [constant(1), constant(2)]);
}

#[test]
fn a_library_copy_that_differs_is_shown_beside_one_that_does_not() {
    // The ROM's `f` has the same body as one library copy; the other
    // library copy stores another value and is compared with none.
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(1))]))],
        &[
            input("liba", object(&[("f", &store(1))])),
            input("libb", object(&[("f", &store(2))])),
        ],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        SYNTHETIC,
        BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(
        (function.verdict, function.complete),
        (Verdict::SeveralCopies, [true, true])
    );
    assert!(function.rom_only.is_empty(), "{function:?}");
    assert_eq!(stored(&function.library_only), [constant(2)]);
}

#[test]
fn copies_of_an_ambiguous_name_show_every_access_no_copy_of_the_other_side_makes() {
    // Two library copies of `f`, each as like the ROM's: the comparison
    // pairs it with neither, and every copy's accesses are shown.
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
        SYNTHETIC,
        BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(
        (function.verdict, function.complete),
        (Verdict::SeveralCopies, [true, true])
    );
    assert_eq!(stored(&function.rom_only), [constant(1)]);
    assert_eq!(stored(&function.library_only), [constant(2), constant(3)]);
}

#[test]
fn copies_compared_with_none_show_no_access_both_sides_make() {
    // The ROM copy is ambiguous between two library copies, each one
    // instruction away from it; one of them stores what it stores.
    let mut other_pad = padded(1, 1);
    other_pad[0] = padded(99, 1)[0];
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &padded(1, 1))]))],
        &[
            input("liba", object(&[("f", &other_pad)])),
            input("libb", object(&[("f", &padded(1, 2))])),
        ],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        SYNTHETIC,
        BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(function.verdict, Verdict::SeveralCopies);
    assert!(function.rom_only.is_empty(), "{function:?}");
    assert_eq!(stored(&function.library_only), [constant(2)]);
}

/// An archive of the members `(name, bytes)`.
fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = b"!<arch>\n".to_vec();
    for (name, bytes) in members {
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            format!("{name}/"),
            0,
            0,
            0,
            644,
            bytes.len()
        );
        archive.extend_from_slice(header.as_bytes());
        archive.extend_from_slice(bytes);
        if bytes.len() % 2 == 1 {
            archive.push(b'\n');
        }
    }
    archive
}

#[test]
fn a_copy_in_an_archive_member_the_analysis_skips_is_unknown() {
    // The comparison holds the skipped member's `f` blocked, paired with
    // the ROM's by name.
    let report = compare(
        "chip",
        &[input("rom", object(&[("f", &store(2))]))],
        &[input(
            "lib",
            archive(&[
                ("h.o", &object(&[("h", &store(3))])),
                ("foreign.o", &foreign()),
            ]),
        )],
        &[],
        &window(),
        &[],
        &BTreeMap::new(),
        SYNTHETIC,
        BUDGET,
    )
    .unwrap();
    let [function] = report.functions.as_slice() else {
        panic!("{:?}", report.functions);
    };
    assert_eq!(
        (function.verdict, function.complete),
        (Verdict::Unknown, [true, false]),
        "{function:?}"
    );
}

#[test]
fn one_copy_a_side_leaves_unanalyzed_is_unknown_however_the_other_is_compared() {
    // One copy each side; the library's lies in skipped code, and the
    // comparison lists the ROM's against a function of another name.
    let elsewhere = Listed::Elsewhere {
        removed: vec![],
        added: vec![],
        complete: [true, true],
        analyzed: true,
    };
    let judged = |unanalyzed| judged(std::slice::from_ref(&elsewhere), [1, 1], unanalyzed);
    assert_eq!(judged([false, true]), (Verdict::Unknown, [true, false]));
    assert_eq!(
        judged([false, false]),
        (Verdict::SeveralCopies, [true, true])
    );
    // A blocked copy is unknown as well.
    let blocked = Listed::Alone {
        build: MmioBuild::New,
        accesses: vec![],
        complete: false,
        analyzed: false,
    };
    assert_eq!(
        self::judged(&[elsewhere.clone(), blocked], [1, 1], [false, false]).0,
        Verdict::Unknown
    );
}

/// An RV32 relocatable object with one function, as its writer makes it.
fn relocatable() -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    object.append_section_data(text, &RET.to_le_bytes(), 4);
    object.add_symbol(Symbol {
        name: b"f".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    object.write().unwrap()
}

#[test]
fn a_pin_is_a_linked_rv32_image_a_library_or_refused() {
    let object = relocatable();
    assert_eq!(linked(&object), Ok(false));
    // The same file as a static executable: an image or the ROM.
    let mut image = object.clone();
    image[16..18].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(linked(&image), Ok(true));
    // A static executable of another machine is refused, not a library.
    let mut other = image.clone();
    other[18..20].copy_from_slice(&62u16.to_le_bytes());
    assert!(linked(&other).unwrap_err().contains("RV32"));
    // A shared object, and what is no ELF, are refused too.
    let mut shared = object.clone();
    shared[16..18].copy_from_slice(&3u16.to_le_bytes());
    assert!(linked(&shared).unwrap_err().contains("type 3"));
    assert!(linked(b"\x7fELF\x01").is_err());
}
