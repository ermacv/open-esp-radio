//! What no source of a kind writes.

use crate::debts::NO_ATTRIBUTE;
use crate::edges::on_the_developers_machine;
use crate::roles::{ProtocolRole, Role, role};
use crate::source::{
    count_differences, group_at, ident_at, marker_counts, production_file_markers, punct_at,
    scan_hits,
};
use crate::tree::{
    TREE, crate_roots, manifests, packages, production_sources, read_toml, root,
    scoped_dependencies, tree,
};
use oer_os_files::Host;
use oer_tools_lint::image_code;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The words of `source` that name an architecture: a RISC-V name
/// (`riscv`, `rv32`, `rv64` in any case, as a word or a part of one), a
/// machine constant (`EM_*`), a header flag of one (`EF_*`) or a
/// relocation type (`R_<ARCH>_*`).
fn architecture_names(source: &str) -> Vec<String> {
    source
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| {
            let lower = word.to_ascii_lowercase();
            lower.contains("riscv")
                || lower.contains("rv32")
                || lower.contains("rv64")
                || word.starts_with("EM_")
                || word.starts_with("EF_")
                || (word.starts_with("R_")
                    && word.get(2..).is_some_and(|rest| {
                        rest.contains('_') && rest.starts_with(|c: char| c.is_ascii_uppercase())
                    }))
        })
        .map(str::to_owned)
        .collect()
}

/// The ELF crate names no architecture: what one architecture gives an ELF
/// file (its relocations, functions, attributes, machine) is its reader's,
/// `analysis/riscv-program` for RV32.
#[test]
fn the_elf_crate_names_no_architecture() {
    let mut sources = Vec::new();
    production_sources(&root().join("analysis/elf/src"), &mut sources);
    assert!(!sources.is_empty(), "the ELF crate has sources");
    let named: Vec<String> = sources
        .iter()
        .flat_map(|(path, text)| {
            architecture_names(text)
                .into_iter()
                .map(move |word| format!("{}: {word}", path.display()))
        })
        .collect();
    assert!(named.is_empty(), "{named:#?}");
}

#[test]
fn an_architecture_is_named_by_its_words_and_constants() {
    for named in [
        "pub mod rv32;",
        "object::Architecture::Riscv32",
        "use crate::riscv;",
        "elf::EM_RISCV.0",
        "EF_RISCV_RVE",
        "R_RISCV_HI20",
        "R_ARM_ABS32",
        "\"rv64imac\"",
    ] {
        assert!(!architecture_names(named).is_empty(), "{named}");
    }
    for clean in [
        "pub fn relocations(&self, index: usize)",
        "R_ = 1; RVALUE",
        "fn header(&self) -> Header",
        "e_machine",
    ] {
        assert!(architecture_names(clean).is_empty(), "{clean}");
    }
}

/// "Portable protocols take no blocking mutex" and "Nothing on the chip enters a
/// critical section" (`CLAUDE.md`, Execution), read from the manifests: no crate under
/// `protocols/`, in the workspace or outside it, names `critical-section`
/// or `embassy-sync` among its direct dependencies or dev-dependencies,
/// target-specific ones included. A dependency's own dependencies are not
/// read: the rule states what a protocol takes itself.
#[test]
fn no_protocol_names_a_critical_section_or_a_blocking_mutex() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let mut found = Vec::new();
    manifests(&root.join("protocols"), &mut found);
    assert!(!found.is_empty(), "the protocols have manifests");
    let offending: Vec<String> = found
        .iter()
        .flat_map(|path| {
            let manifest = read_toml(path);
            let named: BTreeSet<String> = ["dependencies", "dev-dependencies"]
                .into_iter()
                .flat_map(|table| scoped_dependencies(&manifest, &workspace["workspace"], table))
                .filter(|name| name == "critical-section" || name == "embassy-sync")
                .collect();
            let relative = path
                .strip_prefix(&root)
                .unwrap_or(path)
                .display()
                .to_string();
            named
                .into_iter()
                .map(move |name| std::format!("{relative}: {name}"))
        })
        .collect();
    assert!(offending.is_empty(), "{offending:#?}");
}

/// `static_assertions` says in a package's tests what a type of it must not
/// have: no product code takes it.
#[test]
fn static_assertions_are_the_tests_alone() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let asked = |table: &str| {
        packages(&root)
            .into_iter()
            .filter(|(_, manifest)| {
                scoped_dependencies(manifest, &workspace["workspace"], table)
                    .iter()
                    .any(|name| name == "static_assertions")
            })
            .map(|(path, _)| path)
            .collect::<Vec<_>>()
    };
    assert!(!asked("dev-dependencies").is_empty(), "the tests take it");
    for table in ["dependencies", "build-dependencies"] {
        assert_eq!(asked(table), Vec::<String>::new(), "{table}");
    }
}

/// smoltcp is a second reading of the standards that the network's tests
/// check ours against: its one user is `protocols/network/testing/model`,
/// among its dev-dependencies, so no package that another may depend on
/// brings it. Its version is one, and its default features are off.
#[test]
fn smoltcp_is_the_peer_of_the_networks_tests_alone() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let mut asked = Vec::new();
    for (path, manifest) in packages(&root) {
        for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
            if scoped_dependencies(&manifest, &workspace["workspace"], table)
                .iter()
                .any(|name| name == "smoltcp")
            {
                asked.push(std::format!("{path}: {table}"));
            }
        }
    }
    assert_eq!(asked, ["protocols/network/testing/model: dev-dependencies"]);
    let manifest = read_toml(&root.join("protocols/network/testing/model/Cargo.toml"));
    let entry = &manifest["dev-dependencies"]["smoltcp"];
    assert!(
        entry["version"]
            .as_str()
            .is_some_and(|version| version.starts_with('='))
    );
    assert_eq!(entry["default-features"].as_bool(), Some(false));
}

/// The same input, the same bytes: the hashed containers and their hashers,
/// whose order and algorithm are not ours to state.
const HASHED: [&str; 4] = ["HashMap", "HashSet", "DefaultHasher", "RandomState"];

fn hashed(tokens: &[TokenTree], at: usize) -> Option<String> {
    match tokens.get(at)? {
        TokenTree::Ident(word) => HASHED
            .into_iter()
            .find(|name| word == name)
            .map(str::to_owned),
        _ => None,
    }
}

/// `clippy.toml`'s bans of types are an image's, whose code has no such
/// container; the host's code names none either: its containers are
/// ordered.
#[test]
fn the_hosts_code_names_no_hashed_container() {
    let found = scan_hits(&|path| !image_code(path), &hashed, &|_| None)
        .into_iter()
        .map(|(file, name)| format!("{file}: {name}"))
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_hashed_container_is_found_by_its_name_alone() {
    let count = |source: &str| {
        let tokens = source
            .parse::<TokenStream>()
            .expect("tokens")
            .into_iter()
            .collect::<Vec<_>>();
        (0..tokens.len())
            .filter(|at| hashed(&tokens, *at).is_some())
            .count()
    };
    assert_eq!(count("use std::collections::HashMap;"), 1);
    assert_eq!(count("let seen = std::hash::RandomState::new();"), 1);
    assert_eq!(
        count("use std::collections::BTreeMap; const S: &str = \"HashMap\";"),
        0
    );
}

/// Whether a package's production sources are library code an image may
/// reach, for the `dyn` scan: every package under `portable/`, `ip/`,
/// `protocols/`, `soc/`, `hil/images`, `hil/services` and `hil/agent`, and
/// the entry `oer`, but for the radios of a test, on which no product package
/// depends (`no_product_package_depends_on_a_conformance_suite_or_a_model`).
fn reaches_images(path: &str) -> bool {
    if role(path) == Some(Role::Protocol(ProtocolRole::Radios)) {
        return false;
    }
    [
        "portable/",
        "ip/",
        "protocols/",
        "soc/",
        "hil/images/",
        "hil/services/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        || ["oer", "hil/agent"].contains(&path)
}

fn trait_object(word: &str) -> bool {
    word == "dyn"
}

/// The production files of those packages that still hold a trait object,
/// with their exact `dyn` counts and why each stays or what removes it. The
/// list only shrinks.
const TRAIT_OBJECTS: &[(&str, usize, &str)] = &[];

#[test]
fn the_trait_object_scan_takes_library_packages_and_skips_tests_and_tools() {
    for library in [
        "portable/time/values",
        "ip/espressif/aes/block",
        "protocols/network/core",
        "soc/espressif/esp32s31/hal",
        "oer",
        "hil/agent",
        "hil/images/example",
        "hil/services/example",
    ] {
        assert!(reaches_images(library), "{library}");
    }
    for other in [
        "build/image/build",
        "hil/scenarios/example",
        "hil/probes/esp32s31-rx-ring",
        "examples/example",
        "protocols/ieee80211/testing/radios",
    ] {
        assert!(!reaches_images(other), "{other}");
    }
    let fs = tree(&[(
        "lib.rs",
        "pub fn run(f: &mut dyn FnMut()) {}\n#[cfg(test)]\nmod tests { fn t(_: &dyn Fn()) {} }\n// a dyn in a comment\n",
    )]);
    let source = Path::new(TREE).join("lib.rs");
    let mut found = Vec::new();
    production_file_markers(&fs, &source, &trait_object, &mut found);
    assert_eq!(found, [format!("{}: dyn", source.display())]);
}

#[test]
fn library_code_holds_no_trait_object() {
    let root = root();
    let mut found = BTreeMap::new();
    for (path, manifest) in packages(&root)
        .into_iter()
        .filter(|(path, _)| reaches_images(path))
    {
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            found.extend(marker_counts(&Host, &root, &crate_root, &trait_object));
        }
    }
    let known = TRAIT_OBJECTS
        .iter()
        .map(|(file, count, _)| (*file, *count))
        .collect::<Vec<_>>();
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// The files that build a diagnostic record from a register's whole word:
/// the one door of `record_word`, the method a `record-words` entry of the
/// register model gives a read value. A word decides nothing, so a new
/// caller fails here; the developer's tools are aside.
const RECORD_WORD_CALLERS: &[&str] = &[
    // The active state's clock power word, for the PHY's power records.
    "soc/espressif/esp32s31/ip/pmu/block/src/active.rs",
    // The 160 MHz reference's word, for the pair's cold snapshot.
    "soc/espressif/esp32s31/ip/hp-sys-clkrst/block/src/shares.rs",
    "soc/espressif/esp32s31/hal/src/radio/phy/power_words.rs",
    // The RF PLL's parameter word for the radio probe's readings.
    "ip/espressif/fe/block/src/frequency.rs",
    // The sensor's SAR power word for the pair's snapshots.
    "soc/espressif/esp32s31/ip/pmu/block/src/sar.rs",
    // The flash reset probe keeps the flash controllers' words before and
    // after the reset.
    "hil/probes/esp32s31-flash-reset/src/words.rs",
];

/// A call of `.record_word()`.
fn record_word_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let called = ident_at(tokens, at)? == "record_word"
        && group_at(tokens, at + 1, Delimiter::Parenthesis).is_some()
        && at
            .checked_sub(1)
            .is_some_and(|before| punct_at(tokens, before, '.'));
    called.then(|| "record_word".to_owned())
}

#[test]
fn a_registers_record_word_is_taken_only_where_a_record_is_built() {
    // Every package's code, tests among it; the developer's tools aside.
    let callers = scan_hits(
        &|path: &str| !on_the_developers_machine(path),
        &record_word_at,
        NO_ATTRIBUTE,
    )
    .into_iter()
    .map(|(file, _)| file)
    .collect::<BTreeSet<_>>();
    let listed = RECORD_WORD_CALLERS
        .iter()
        .map(|file| (*file).to_owned())
        .collect::<BTreeSet<_>>();
    let new = callers.difference(&listed).collect::<Vec<_>>();
    let gone = listed.difference(&callers).collect::<Vec<_>>();
    assert!(
        new.is_empty() && gone.is_empty(),
        "new callers {new:?}; listed without a call {gone:?}"
    );
}
