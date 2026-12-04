use super::*;
use oer_tools_os_durable::Memory;
use std::path::Path;

/// The header most cases inspect.
const API: &str = "components/api/include/api.h";

/// The root of every case's synthetic tree, which is the records' root.
const ROOT: &str = "/idf";

/// Every recorded compiler stage: its case, its file name
/// ([`headers::recorded_path`]) and its text.
const RECORDED: [(&str, &str, &str); 27] = [
    (
        "chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded",
        "components__api__include__api.h.sizes.json",
        include_str!(
            "fixtures/chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded/components__api__include__api.h.sizes.json"
        ),
    ),
    (
        "chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded",
        "components__api__include__api.h.types.json",
        include_str!(
            "fixtures/chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded/components__api__include__api.h.types.json"
        ),
    ),
    (
        "compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words",
        "components__api__include__api.h.sizes.json",
        include_str!(
            "fixtures/compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words/components__api__include__api.h.sizes.json"
        ),
    ),
    (
        "compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words",
        "components__api__include__api.h.types.json",
        include_str!(
            "fixtures/compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words/components__api__include__api.h.types.json"
        ),
    ),
    (
        "conflicting_header_contracts_are_not_silently_resolved",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/conflicting_header_contracts_are_not_silently_resolved/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "conflicting_header_contracts_are_not_silently_resolved",
        "components__api__include__api.h.sizes.json",
        include_str!(
            "fixtures/conflicting_header_contracts_are_not_silently_resolved/components__api__include__api.h.sizes.json"
        ),
    ),
    (
        "conflicting_header_contracts_are_not_silently_resolved",
        "components__api__include__api.h.types.json",
        include_str!(
            "fixtures/conflicting_header_contracts_are_not_silently_resolved/components__api__include__api.h.types.json"
        ),
    ),
    (
        "conflicting_header_contracts_are_not_silently_resolved",
        "components__api__include__other.h.declarations.json",
        include_str!(
            "fixtures/conflicting_header_contracts_are_not_silently_resolved/components__api__include__other.h.declarations.json"
        ),
    ),
    (
        "conflicting_header_contracts_are_not_silently_resolved",
        "components__api__include__other.h.sizes.json",
        include_str!(
            "fixtures/conflicting_header_contracts_are_not_silently_resolved/components__api__include__other.h.sizes.json"
        ),
    ),
    (
        "conflicting_header_contracts_are_not_silently_resolved",
        "components__api__include__other.h.types.json",
        include_str!(
            "fixtures/conflicting_header_contracts_are_not_silently_resolved/components__api__include__other.h.types.json"
        ),
    ),
    (
        "enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict",
        "components__api__include__api.h.sizes.json",
        include_str!(
            "fixtures/enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict/components__api__include__api.h.sizes.json"
        ),
    ),
    (
        "enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict",
        "components__api__include__api.h.types.json",
        include_str!(
            "fixtures/enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict/components__api__include__api.h.types.json"
        ),
    ),
    (
        "enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict",
        "components__api__include__other.h.declarations.json",
        include_str!(
            "fixtures/enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict/components__api__include__other.h.declarations.json"
        ),
    ),
    (
        "enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict",
        "components__api__include__other.h.types.json",
        include_str!(
            "fixtures/enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict/components__api__include__other.h.types.json"
        ),
    ),
    (
        "rejected_header_context_supplies_no_recovery_based_facts",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/rejected_header_context_supplies_no_recovery_based_facts/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "source_locations_survive_includes_and_macro_expansions",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/source_locations_survive_includes_and_macro_expansions/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "source_locations_survive_includes_and_macro_expansions",
        "components__api__include__api.h.sizes.json",
        include_str!(
            "fixtures/source_locations_survive_includes_and_macro_expansions/components__api__include__api.h.sizes.json"
        ),
    ),
    (
        "source_locations_survive_includes_and_macro_expansions",
        "components__api__include__api.h.types.json",
        include_str!(
            "fixtures/source_locations_survive_includes_and_macro_expansions/components__api__include__api.h.types.json"
        ),
    ),
    (
        "source_locations_survive_includes_and_macro_expansions",
        "components__api__include__dependency.h.declarations.json",
        include_str!(
            "fixtures/source_locations_survive_includes_and_macro_expansions/components__api__include__dependency.h.declarations.json"
        ),
    ),
    (
        "source_locations_survive_includes_and_macro_expansions",
        "components__api__include__dependency.h.sizes.json",
        include_str!(
            "fixtures/source_locations_survive_includes_and_macro_expansions/components__api__include__dependency.h.sizes.json"
        ),
    ),
    (
        "source_locations_survive_includes_and_macro_expansions",
        "components__api__include__dependency.h.types.json",
        include_str!(
            "fixtures/source_locations_survive_includes_and_macro_expansions/components__api__include__dependency.h.types.json"
        ),
    ),
    (
        "unsupported_abis_are_reported_and_never_become_contracts",
        "components__api__include__api.h.declarations.json",
        include_str!(
            "fixtures/unsupported_abis_are_reported_and_never_become_contracts/components__api__include__api.h.declarations.json"
        ),
    ),
    (
        "unsupported_abis_are_reported_and_never_become_contracts",
        "components__api__include__api.h.sizes.json",
        include_str!(
            "fixtures/unsupported_abis_are_reported_and_never_become_contracts/components__api__include__api.h.sizes.json"
        ),
    ),
    (
        "unsupported_abis_are_reported_and_never_become_contracts",
        "components__api__include__api.h.types.json",
        include_str!(
            "fixtures/unsupported_abis_are_reported_and_never_become_contracts/components__api__include__api.h.types.json"
        ),
    ),
];

/// The case named `name` written in memory at [`ROOT`]. No test runs the
/// compiler: an inspection reads the case's recorded stages.
fn fixture(name: &str) -> (Memory, Options, &'static cases::Case) {
    let case = cases::case(name).unwrap_or_else(|| panic!("{name} is no case"));
    let fs = Memory::new();
    let options =
        cases::materialize(&fs, case, Path::new(ROOT), "/nonexistent/clang".as_ref()).unwrap();
    (fs, options, case)
}

/// The inspection of `case`'s headers in `fs`, each compiler stage answered
/// by its recorded stage, whose text and header must be the request's.
fn inspect(
    fs: &Memory,
    options: &Options,
    case: &cases::Case,
    names: &[&str],
    output: &Path,
) -> headers::Findings {
    assert_eq!(names, case.names, "the test asks for its case's names");
    let names: BTreeSet<String> = names.iter().map(|s| (*s).to_owned()).collect();
    let (root, headers) = headers::selection(fs, options).unwrap();
    let mut inspection = headers::Inspection::new(
        fs,
        &options.chip,
        root.clone(),
        headers,
        &names,
        "synthetic-pin",
        output,
    );
    while let Some(request) = inspection.request().unwrap() {
        let relative = request
            .header
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let file = headers::recorded_path(Path::new(""), &relative, request.stage);
        let text = RECORDED
            .iter()
            .find(|(name, recorded, _)| *name == case.name && Path::new(recorded) == file)
            .map(|(_, _, text)| *text)
            .unwrap_or_else(|| panic!("{}: no record {}", case.name, file.display()));
        let recorded: headers::RecordedStage = serde_json::from_str(text).unwrap();
        // The record answers this request: the same unit, the same header.
        assert_eq!(
            recorded.extra, request.extra,
            "{}: {relative} {}",
            case.name, request.stage
        );
        assert_eq!(
            recorded.header_sha256,
            oer_tools_os_durable::sha256_file(fs, &request.header).unwrap(),
            "{}: {relative} was recorded from another text",
            case.name
        );
        let tree = match (recorded.tree, recorded.refusal) {
            (Some(tree), None) => {
                Ok(ast::parse(serde_json::to_string(&tree).unwrap().as_bytes()).unwrap())
            }
            (None, Some(reason)) => Err(reason),
            _ => panic!("{}: a record holds a tree or a refusal", file.display()),
        };
        inspection.advance(tree).unwrap();
    }
    inspection.finish()
}

#[test]
fn every_record_belongs_to_a_case() {
    for (name, file, _) in RECORDED {
        assert!(cases::case(name).is_some(), "{name}/{file}");
    }
}

#[test]
fn a_refusal_gives_the_compiler_s_first_error() {
    assert_eq!(
        headers::refusal(
            b"note: in file\n/idf/a.h:1:1: error: unknown type name 'x'\nerror: second\n"
        ),
        "unknown type name 'x'"
    );
    assert_eq!(
        headers::refusal(b"warning only\n"),
        "compiler rejected the header context"
    );
}

#[test]
fn a_location_without_a_file_takes_the_last_one_named() {
    let tree = ast::parse(
        br#"{"inner":[{"loc":{"offset":1,"col":2,"file":"/a.h"}},{"loc":{"offset":3,"col":4}},{"loc":{"offset":5,"col":6,"includedFrom":{"file":"/b.h"}}}]}"#,
    )
    .unwrap();
    let files: Vec<_> = ast::children(&tree)
        .iter()
        .map(|node| node["loc"]["actualFile"].as_str().unwrap())
        .collect();
    // includedFrom names the include parent: the cursor stays on /a.h.
    assert_eq!(files, ["/a.h", "/a.h", "/a.h"]);
}

#[test]
fn compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words() {
    let (fs, options, case) =
        fixture("compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words");
    let r = inspect(
        &fs,
        &options,
        case,
        &["empty", "scalar", "wide", "many", "callback", "adjusted"],
        Path::new("/output"),
    );
    assert!(r.conflicts.is_empty());
    let contracts: BTreeMap<_, _> = r
        .signatures
        .iter()
        .map(|(n, s)| (n.as_str(), (s.arguments, s.result.as_str())))
        .collect();
    assert_eq!(
        contracts,
        BTreeMap::from([
            ("empty", (0, "void")),
            ("scalar", (2, "u32")),
            ("wide", (3, "u64")),
            ("many", (8, "void")),
            ("callback", (0, "u32")),
            ("adjusted", (2, "void"))
        ])
    );
    assert_eq!(
        r.signatures["wide"].source,
        "esp-idf@synthetic-pin/components/api/include/api.h:4"
    );
    assert_eq!(
        r.signatures["wide"].sha256,
        oer_tools_os_durable::sha256_file(&fs, &Path::new(ROOT).join(API)).unwrap()
    );
}

#[test]
fn unsupported_abis_are_reported_and_never_become_contracts() {
    let (fs, options, case) = fixture("unsupported_abis_are_reported_and_never_become_contracts");
    let r = inspect(
        &fs,
        &options,
        case,
        &[
            "aggregate",
            "floating",
            "variadic",
            "old_style",
            "supported",
        ],
        Path::new("/output"),
    );
    assert_eq!(
        r.signatures.keys().map(String::as_str).collect::<Vec<_>>(),
        ["supported"]
    );
    for (name, reason) in [
        ("aggregate", "aggregate"),
        ("floating", "floating"),
        ("variadic", "variadic"),
        ("old_style", "prototype"),
    ] {
        assert!(
            r.unsupported[name].iter().any(|r| r.contains(reason)),
            "{name}: {:?}",
            r.unsupported
        );
    }
}

#[test]
fn source_locations_survive_includes_and_macro_expansions() {
    let (fs, options, case) = fixture("source_locations_survive_includes_and_macro_expansions");
    let r = inspect(
        &fs,
        &options,
        case,
        &["dependency", "expanded", "after"],
        Path::new("/output"),
    );
    assert_eq!(
        r.signatures["dependency"].source,
        "esp-idf@synthetic-pin/components/api/include/dependency.h:2"
    );
    assert_eq!(
        r.signatures["expanded"].source,
        "esp-idf@synthetic-pin/components/api/include/api.h:3"
    );
    assert_eq!(
        r.signatures["after"].source,
        "esp-idf@synthetic-pin/components/api/include/api.h:4"
    );
}

#[test]
fn chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded() {
    let (fs, options, case) =
        fixture("chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded");
    let r = inspect(&fs, &options, case, &["selected"], Path::new("/output"));
    assert_eq!(r.signatures["selected"].arguments, 1);
    assert!(r.conflicts.is_empty());
}

#[test]
fn conflicting_header_contracts_are_not_silently_resolved() {
    let (fs, options, case) = fixture("conflicting_header_contracts_are_not_silently_resolved");
    let r = inspect(&fs, &options, case, &["conflicting"], Path::new("/output"));
    assert_eq!(r.conflicts["conflicting"].len(), 2);
}

#[test]
fn rejected_header_context_supplies_no_recovery_based_facts() {
    let (fs, options, case) = fixture("rejected_header_context_supplies_no_recovery_based_facts");
    let r = inspect(
        &fs,
        &options,
        case,
        &["invalid", "apparently_valid"],
        Path::new("/output"),
    );
    assert!(r.signatures.is_empty());
    assert!(!r.failed_candidates["apparently_valid"].is_empty());
    // The context's refusal is recorded with the compiler's reason.
    assert_eq!(
        r.failed_contexts
            .get("components/api/include/api.h")
            .map(String::as_str),
        Some("unknown type name 'missing_type'")
    );
}

#[test]
fn enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict() {
    let (fs, options, case) =
        fixture("enum_widths_come_from_the_compiler_and_unsupported_redeclarations_conflict");
    let r = inspect(
        &fs,
        &options,
        case,
        &["enumeration", "conflicting"],
        Path::new("/output"),
    );
    assert_eq!(r.signatures["enumeration"].arguments, 3);
    assert_eq!(r.signatures["enumeration"].result, "u64");
    assert!(!r.conflicts["conflicting"].is_empty());
}

#[test]
fn a_tree_configured_for_another_chip_is_refused_by_its_scan() {
    let (fs, options, _) =
        fixture("chip_configuration_selects_the_declaration_and_other_chip_headers_are_excluded");
    fs.put(&options.sdkconfig, b"#define CONFIG_IDF_TARGET_ESP32 1\n")
        .unwrap();
    let error = headers::selection(&fs, &options).unwrap_err();
    assert_eq!(error.to_string(), "sdkconfig does not select esp32s31");
}

#[test]
fn the_scan_takes_the_chip_s_headers_and_follows_no_link() {
    use oer_tools_os_durable::FileSystem as _;
    let (fs, options, _) =
        fixture("compiler_resolves_typedefs_pointers_and_rv32_wide_argument_words");
    let root = Path::new(ROOT);
    for path in [
        "components/soc/esp32s31/include/chip.h",
        "components/soc/esp32/include/other.h",
        "components/api/test/include/test.h",
        "components/api/include/notes.txt",
    ] {
        fs.put(&root.join(path), b"\n").unwrap();
    }
    fs.create_symlink(&root.join(API), &root.join("components/api/include/link.h"))
        .unwrap();
    let (selected_root, headers) = headers::selection(&fs, &options).unwrap();
    assert_eq!(selected_root, root);
    assert_eq!(
        headers,
        [
            root.join(API),
            root.join("components/common/include/esp_err.h"),
            root.join("components/soc/esp32s31/include/chip.h"),
        ]
    );
}
