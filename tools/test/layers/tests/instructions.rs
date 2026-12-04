#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![allow(clippy::expect_used, reason = "test code: a test may panic")]
//! Architectural instructions have one owner; entry/trap ABI assembly is separate.
use std::{
    io,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{FileSystem, Host, Kind, Memory};
use proc_macro2::{TokenStream, TokenTree};

// Only these crates/files may own assembly outside the instruction API.
const ABI_ASSEMBLY: &[(&str, &[&str])] = &[
    ("chips/family/platform/bootstrap", &["src/entry.rs"]),
    (
        "chips/family/platform/runtime",
        &["src/entry.rs", "src/stacks.rs"],
    ),
];

// These source inputs are the text of the host analysis tests' committed
// objects, assembled by hand with the pinned toolchain
// (`tools/analysis/cli/tests/fixtures/README.md`), and of the stack
// analysis' committed fixtures, which its toolchain test rebuilds
// (`tools/image/stack/fixtures/README.md`), not linked into firmware.
// Assembly inside string literals needs no exception.
const HOST_COMPILER_FIXTURES: &[&str] = &[
    "tools/analysis/cli/tests/fixtures/argument_summaries.rs",
    "tools/analysis/cli/tests/fixtures/call_results.rs",
    "tools/analysis/cli/tests/fixtures/collision_caller.rs",
    "tools/analysis/cli/tests/fixtures/collision_other.rs",
    "tools/analysis/cli/tests/fixtures/contract_conflicts.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_01.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_02.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_03.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_04.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_05.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_06.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_07.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_08.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_09.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_10.rs",
    "tools/analysis/cli/tests/fixtures/exact_sinks_11.rs",
    "tools/analysis/cli/tests/fixtures/finite_rmw.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_01.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_02.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_03.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_04.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_05.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_06.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_07.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_08.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_09.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_10.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_11.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_12.rs",
    "tools/analysis/cli/tests/fixtures/idf_contracts_13.rs",
    "tools/analysis/cli/tests/fixtures/linked_alias_caller.rs",
    "tools/analysis/cli/tests/fixtures/linked_caller.rs",
    "tools/analysis/cli/tests/fixtures/linked_rom.rs",
    "tools/analysis/cli/tests/fixtures/named_callee_external.rs",
    "tools/analysis/cli/tests/fixtures/preservation_witnesses.rs",
    "tools/analysis/cli/tests/fixtures/read_uses.rs",
    "tools/analysis/cli/tests/fixtures/refused_audit_memory.rs",
    "tools/analysis/cli/tests/fixtures/shared_port.rs",
    "tools/analysis/cli/tests/fixtures/stored_provenance.rs",
    "tools/analysis/cli/tests/fixtures/stored_scoped.rs",
    "tools/analysis/cli/tests/fixtures/unknown_stack.rs",
    "tools/image/stack/fixtures/pcrel-another-use/main.rs",
    "tools/image/stack/fixtures/pcrel-bypass-low/main.rs",
    "tools/image/stack/fixtures/pcrel-bypass-store/main.rs",
    "tools/image/stack/fixtures/pcrel-dead-value/main.rs",
    "tools/image/stack/fixtures/pcrel-label-identity/main.rs",
    "tools/image/stack/fixtures/pcrel-marker-8/main.rs",
    "tools/image/stack/fixtures/pcrel-moved-base/main.rs",
    "tools/image/stack/fixtures/pcrel-overwritten/main.rs",
    "tools/image/stack/fixtures/pcrel-program/main.rs",
    "tools/image/stack/fixtures/pcrel-store-low/main.rs",
    "tools/image/stack/fixtures/pcrel-unknown-store/main.rs",
];

fn allowed(package: &str, file: &str, instruction: &str) -> bool {
    if instruction == "asm" {
        return package == "portable/riscv";
    }
    ABI_ASSEMBLY
        .iter()
        .any(|(owner, files)| package == *owner && files.contains(&file))
        || package == "chips/esp32s31/platform/bootstrap"
        || package.starts_with("hil/probes/")
}

fn assembly(tokens: TokenStream, found: &mut Vec<String>) {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    for pair in tokens.windows(2) {
        if let [TokenTree::Ident(name), TokenTree::Punct(bang)] = pair
            && bang.as_char() == '!'
            && ["asm", "global_asm", "naked_asm"].contains(&name.to_string().as_str())
        {
            found.push(name.to_string());
        }
    }
    for token in tokens {
        if let TokenTree::Group(group) = token {
            assembly(group.stream(), found);
        }
    }
}

/// What `path` names, through a symbolic link; `None` where nothing answers.
fn kind(fs: &dyn FileSystem, path: &Path) -> Option<Kind> {
    fs.metadata(path).ok().map(|metadata| metadata.kind)
}

fn read_to_string(fs: &dyn FileSystem, path: &Path) -> io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn sources(fs: &dyn FileSystem, directory: &Path, files: &mut Vec<PathBuf>) {
    for name in fs.read_dir(directory).expect("source tree is readable") {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if !["target", ".git"].contains(&name.to_string_lossy().as_ref()) {
                sources(fs, &path, files);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

/// The assembly outside its owners in the tree `fs` holds below `root`.
fn violations(fs: &dyn FileSystem, root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    sources(fs, root, &mut files);
    let mut violations = Vec::new();
    for path in files {
        let relative = path.strip_prefix(root).expect("source is below root");
        if HOST_COMPILER_FIXTURES.contains(&relative.to_string_lossy().as_ref()) {
            continue;
        }
        let owner = path
            .ancestors()
            .skip(1)
            .find(|directory| kind(fs, &directory.join("Cargo.toml")) == Some(Kind::File))
            .expect("each source has a package manifest");
        let package = owner.strip_prefix(root).expect("package is below root");
        let file = path.strip_prefix(owner).expect("source is below package");
        let text = read_to_string(fs, &path).expect("source is readable");
        if !text.contains("asm") {
            continue;
        }
        let tokens = text.parse().expect("Rust source tokenizes");
        let mut found = Vec::new();
        assembly(tokens, &mut found);
        for instruction in found {
            if !allowed(
                &package.to_string_lossy(),
                &file.to_string_lossy(),
                &instruction,
            ) {
                violations.push(format!("{}: {instruction}!", path.display()));
            }
        }
    }
    violations.sort();
    violations
}

fn assert_instruction_boundary(fs: &dyn FileSystem, root: &Path) {
    assert_eq!(
        violations(fs, root),
        Vec::<String>::new(),
        "assembly instruction ownership"
    );
}

#[test]
fn architectural_instructions_stay_in_oer_riscv() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    assert_instruction_boundary(&Host, &root);
}

/// The synthetic tree's root.
const TREE: &str = "/tree";

/// A tree of `files`, each a path below [`TREE`] with its text.
fn tree(files: &[(&str, &str)]) -> Memory {
    let fs = Memory::new();
    for (path, text) in files {
        fs.put(&Path::new(TREE).join(path), text.as_bytes())
            .expect("fixture file");
    }
    fs
}

#[test]
#[should_panic(expected = "assembly instruction ownership")]
fn a_new_crate_with_asm_is_rejected_even_below_the_unsafe_boundary() {
    let fs = tree(&[
        (
            "hil/probes/unreviewed/Cargo.toml",
            "[package]\nname = 'unreviewed'\n",
        ),
        (
            "hil/probes/unreviewed/src/lib.rs",
            "pub fn wait() { unsafe { core::arch::asm!(\"wfi\"); } }",
        ),
    ]);
    assert_instruction_boundary(&fs, Path::new(TREE));
}

#[test]
fn inline_assembly_in_integration_tests_is_rejected() {
    for package in [
        "portable/unreviewed",
        "hil/probes/unreviewed",
        "tools/analysis/cli",
    ] {
        let source = format!("{package}/tests/instructions.rs");
        let fs = tree(&[
            (
                &format!("{package}/Cargo.toml"),
                "[package]\nname = 'unreviewed'\n",
            ),
            (
                &source,
                "pub fn wait() { unsafe { core::arch::asm!(\"wfi\"); } }",
            ),
        ]);
        assert_eq!(
            violations(&fs, Path::new(TREE)),
            [format!("{}: asm!", Path::new(TREE).join(source).display())]
        );
    }
}

#[test]
fn only_listed_host_compiler_fixtures_are_skipped() {
    let fs = tree(&[(
        "tools/analysis/cli/Cargo.toml",
        "[package]\nname = 'unreviewed'\n",
    )]);
    let root = Path::new(TREE);
    for fixture in HOST_COMPILER_FIXTURES {
        fs.put(&root.join(fixture), b"core::arch::global_asm!(\"ret\");")
            .expect("fixture source");
    }
    assert_instruction_boundary(&fs, root);
    let source = root.join("tools/analysis/cli/tests/fixtures/unreviewed.rs");
    fs.put(&source, b"core::arch::global_asm!(\"ret\");")
        .expect("fixture source");
    assert_eq!(
        violations(&fs, root),
        [format!("{}: global_asm!", source.display())]
    );
}

#[test]
fn abi_exceptions_do_not_allow_inline_operations_or_other_files() {
    assert!(allowed("portable/riscv", "src/instructions.rs", "asm"));
    for instruction in ["asm", "global_asm", "naked_asm"] {
        assert!(!allowed(
            "chips/family/platform/bootstrap",
            "src/runtime.rs",
            instruction
        ));
    }
    assert!(allowed(
        "chips/family/platform/runtime",
        "src/stacks.rs",
        "global_asm"
    ));
    assert!(!allowed(
        "chips/family/platform/runtime",
        "src/stacks.rs",
        "asm"
    ));
    assert!(!allowed(
        "chips/family/platform/runtime",
        "src/other.rs",
        "naked_asm"
    ));
    assert!(!allowed("portable/mmio", "src/lib.rs", "asm"));
    let mut found = Vec::new();
    assembly(
        "// asm!(\"wfi\");\nconst EXAMPLE: &str = r#\"asm!(\"wfi\");\"#;"
            .parse()
            .expect("comments and strings tokenize"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "assembly text in host fixtures is not code"
    );
}
