//! The three lists of lints, and what a source may silence of them.

use crate::roles::{Role, role};
use crate::source::{
    AttributeFinder, Finder, Select, group_at, is_test_condition, punct_at, scan_hits, split_commas,
};
use crate::state::state_code;
use crate::tree::{every_file, packages, read_toml, root, rust_files};
use oer_tools_lint::image_code;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn clippy_configs(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("source tree") {
        let entry = entry.expect("source entry");
        let path = entry.path();
        if path.is_dir() {
            if ![".git", "target"].contains(&entry.file_name().to_string_lossy().as_ref()) {
                clippy_configs(&path, found);
            }
        } else if entry.file_name() == "clippy.toml" {
            found.push(path);
        } else {
            // Not a configuration.
        }
    }
}

/// Clippy reads the nearest `clippy.toml` and merges none, so one file
/// serves the tree: a second would lose every ban it does not repeat.
#[test]
fn one_clippy_configuration_serves_the_tree() {
    let root = root();
    let mut configs = Vec::new();
    clippy_configs(&root, &mut configs);
    assert_eq!(configs, [root.join("clippy.toml")]);
}

/// The lints of `table` in the root manifest, each with its level.
fn listed_lints(manifest: &toml::Value, path: &[&str]) -> BTreeMap<String, String> {
    path.iter()
        .try_fold(manifest, |table, key| table.get(key))
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .map(|(lint, level)| {
            let level = level
                .as_str()
                .or_else(|| level.get("level").and_then(toml::Value::as_str))
                .unwrap_or_default();
            (lint.clone(), level.to_owned())
        })
        .collect()
}

/// The three lists of the root manifest, each lint in one of them: the
/// rules of all code and of all tests, of all code without its tests, and of
/// an image's code alone.
const LISTS: [(&str, &[&str]); 3] = [
    ("all code and all tests", &["workspace", "lints", "clippy"]),
    (
        "all code without its tests",
        &[
            "workspace",
            "metadata",
            "open-radio",
            "code-lints",
            "clippy",
        ],
    ),
    (
        "an image's code alone",
        &[
            "workspace",
            "metadata",
            "open-radio",
            "image-lints",
            "clippy",
        ],
    ),
];

/// What is wrong with the lists of the root manifest.
fn faults_of_the_lists(manifest: &toml::Value) -> Vec<String> {
    let [common, code, image] = LISTS.map(|(name, path)| (name, listed_lints(manifest, path)));
    let mut faults = Vec::new();
    for (name, list) in [&code, &image] {
        for (lint, level) in list {
            if level != "deny" {
                faults.push(format!("{lint} is \"{level}\" in the list of {name}"));
            }
            // Denied in the first, it would hold every test again.
            if common.1.get(lint).is_some_and(|level| level != "allow") {
                faults.push(format!(
                    "{lint} is in the lists of {} and of {name}",
                    common.0
                ));
            }
        }
    }
    for lint in code.1.keys().filter(|lint| image.1.contains_key(*lint)) {
        faults.push(format!(
            "{lint} is in the lists of {} and of {}",
            code.0, image.0
        ));
    }
    for (lint, level) in &common.1 {
        if level == "allow" && !code.1.contains_key(lint) && !image.1.contains_key(lint) {
            faults.push(format!("{lint} is allowed, and no other list has it"));
        }
    }
    faults
}

#[test]
fn each_lint_is_in_one_of_the_three_lists() {
    let faults = faults_of_the_lists(&read_toml(&root().join("Cargo.toml")));
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn a_lint_in_two_lists_or_in_none_is_found() {
    let (code, image) = (
        "panic = \"deny\"\nunwrap_used = \"deny\"\n",
        "disallowed_types = \"deny\"\n",
    );
    let faults = |common: &str, code: &str, image: &str| {
        let manifest: toml::Value = toml::from_str(&format!(
            "[workspace.lints.clippy]\n{common}\n\
             [workspace.metadata.open-radio.code-lints.clippy]\n{code}\n\
             [workspace.metadata.open-radio.image-lints.clippy]\n{image}"
        ))
        .expect("a manifest");
        faults_of_the_lists(&manifest)
    };
    let common = "todo = \"deny\"\ndisallowed_types = \"allow\"";
    assert!(faults(common, code, image).is_empty());
    assert_eq!(
        faults("panic = \"deny\"", code, image),
        ["panic is in the lists of all code and all tests and of all code without its tests"]
    );
    assert_eq!(
        faults("", code, &format!("{image}panic = \"deny\"")),
        ["panic is in the lists of all code without its tests and of an image's code alone"]
    );
    assert_eq!(
        faults("todo = \"allow\"", code, image),
        ["todo is allowed, and no other list has it"]
    );
    assert_eq!(
        faults(
            "",
            &code.replace("panic = \"deny\"", "panic = \"warn\""),
            image
        ),
        ["panic is \"warn\" in the list of all code without its tests"]
    );
}

/// The inner attributes of a source, of its root and of each module in it,
/// that silence a lint where Clippy does not ask why: an `allow`
/// (`allow_attributes` reads outer ones alone), anything for tests alone, and
/// either lint that asks for the reason.
fn silent_attributes(tokens: TokenStream) -> Vec<String> {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut found = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        if punct_at(&tokens, at, '#')
            && punct_at(&tokens, at + 1, '!')
            && let Some(attribute) = group_at(&tokens, at + 2, Delimiter::Bracket)
        {
            let text = attribute.stream().to_string().replace([' ', '\n'], "");
            let silences = text.contains("allow(") || text.contains("expect(");
            if text.contains("allow(")
                || (silences && text.starts_with("cfg_attr(test,"))
                || (silences && text.contains("clippy::allow_attributes"))
            {
                found.push(text);
            }
        }
        if let TokenTree::Group(group) = token {
            found.extend(silent_attributes(group.stream()));
        }
    }
    found
}

/// The Rust sources of the tree but fixtures, which are test inputs.
fn sources_but_fixtures() -> Vec<(String, String)> {
    let root = root();
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    files
        .into_iter()
        .filter_map(|file| {
            let relative = file.strip_prefix(&root).expect("below the root");
            let fixture = relative.components().any(|part| {
                ["fixtures", "fixture", "ui", "cases"]
                    .contains(&part.as_os_str().to_string_lossy().as_ref())
            });
            (!fixture).then(|| {
                let source = std::fs::read_to_string(&file).expect("a source");
                (relative.to_string_lossy().into_owned(), source)
            })
        })
        .collect()
}

#[test]
fn no_source_silences_a_lint_in_silence_or_for_its_tests() {
    let found = sources_but_fixtures()
        .into_iter()
        .filter(|(_, source)| source.contains("#!["))
        .flat_map(|(file, source)| {
            silent_attributes(source.parse().expect("a source tokenizes"))
                .into_iter()
                .map(move |attribute| format!("{file}: {attribute}"))
        })
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_silent_attribute_is_found_in_each_of_its_forms() {
    let found = |source: &str| silent_attributes(source.parse().expect("tokens")).len();
    for source in [
        "#![allow(clippy::panic, reason = \"x\")]",
        "#![cfg_attr(test, allow(clippy::panic, reason = \"x\"))]",
        "#![cfg_attr(test, expect(clippy::todo, reason = \"x\"))]",
        "#![cfg_attr(feature = \"y\", allow(dead_code))]",
        "#![expect(clippy::allow_attributes, reason = \"x\")]",
        "#![expect(clippy::allow_attributes_without_reason, reason = \"x\")]",
        "mod tests { #![allow(clippy::panic, reason = \"x\")] }",
        "mod a { mod b { #![allow(dead_code)] } }",
    ] {
        assert_eq!(found(source), 1, "{source}");
    }
    for source in [
        "#![expect(clippy::indexing_slicing, reason = \"x\")]",
        "#![cfg_attr(target_arch = \"riscv32\", expect(clippy::panic, reason = \"x\"))]",
        "#![cfg_attr(test, feature(type_alias_impl_trait))]",
        "#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]",
        "#![forbid(unsafe_code)]",
        "const S: &str = \"#![allow(dead_code)]\";",
    ] {
        assert_eq!(found(source), 0, "{source}");
    }
}

/// The lints of the three lists and of the compiler's, without their tool.
fn listed() -> BTreeSet<String> {
    let manifest = read_toml(&root().join("Cargo.toml"));
    LISTS
        .iter()
        .map(|(_, path)| *path)
        .chain([["workspace", "lints", "rust"].as_slice()])
        .flat_map(|path| listed_lints(&manifest, path))
        .filter(|(lint, _)| lint != "warnings")
        .map(|(lint, _)| lint)
        .collect()
}

/// The lints a crate root of `source` states again: one of `listed` in a
/// `deny`, a `warn` or a `forbid`, but `forbid(unsafe_code)`, which nothing
/// below undoes.
fn restated(source: &str, listed: &BTreeSet<String>) -> Vec<String> {
    let file = syn::parse_file(source).expect("a crate root parses");
    file.attrs
        .iter()
        .filter_map(|attribute| {
            let list = attribute.meta.require_list().ok()?;
            Some((list.path.get_ident()?.to_string(), list.tokens.to_string()))
        })
        .flat_map(|(word, tokens)| {
            let text = format!("{word}({tokens})").replace([' ', '\n'], "");
            let states = ["deny(", "warn(", "forbid("]
                .iter()
                .any(|level| text.contains(level));
            text.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
                .filter(|lint| {
                    states
                        && listed.contains(*lint)
                        && !(word == "forbid" && *lint == "unsafe_code")
                })
                .map(|lint| format!("{word}: {lint}"))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn no_crate_root_repeats_a_listed_lint() {
    let listed = listed();
    let found = sources_but_fixtures()
        .into_iter()
        .filter(|(file, _)| {
            file.ends_with("src/lib.rs")
                || file.ends_with("src/main.rs")
                || Path::new(file)
                    .parent()
                    .is_some_and(|directory| directory.ends_with("tests"))
        })
        .flat_map(|(file, source)| {
            restated(&source, &listed)
                .into_iter()
                .map(move |lint| format!("{file}: {lint}"))
        })
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_restated_lint_is_found_and_one_of_no_list_is_not() {
    let listed = ["unsafe_code", "mem_forget"].map(str::to_owned).into();
    let found = |source: &str| restated(source, &listed).len();
    assert_eq!(found("#![deny(unsafe_code, clippy::mem_forget)]"), 2);
    assert_eq!(
        found("#![cfg_attr(not(test), warn(clippy::mem_forget))]"),
        1
    );
    assert_eq!(found("#![forbid(clippy::mem_forget)]"), 1);
    assert_eq!(found("#![forbid(unsafe_code)]"), 0);
    assert_eq!(found("#![deny(missing_docs)]"), 0);
    assert_eq!(found("#![expect(clippy::mem_forget, reason = \"x\")]"), 0);
}

/// The lints a line of the page of the checks names: the names in backticks
/// after the word "lint" in its clause, a remark in brackets apart.
fn named_lints(line: &str) -> Vec<String> {
    let mut depth = 0_usize;
    let mut plain = String::new();
    for character in line.chars() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(character),
            _ => {}
        }
    }
    let mut named = Vec::new();
    for clause in plain.split([';', '|']) {
        let mut said = false;
        // Outside and inside of backticks, by turns.
        for (turn, text) in clause.split('`').enumerate() {
            if turn % 2 == 0 {
                said |= text
                    .split(|character: char| !character.is_ascii_alphabetic())
                    .any(|word| ["lint", "lints", "Lint", "Lints"].contains(&word));
            } else if said
                && text.contains(|character: char| character.is_ascii_lowercase())
                && text
                    .chars()
                    .all(|character| character == '_' || character.is_ascii_lowercase())
            {
                named.push(text.to_owned());
            } else {
                // A file, a type, or a name of another clause.
            }
        }
    }
    named
}

/// The page of the checks says what holds each rule: a lint of the lists that
/// it does not name holds something nobody reads of, and one it names that no
/// list has holds nothing.
#[test]
fn the_page_of_the_checks_and_the_lists_agree() {
    let page = include_str!("../../../../../docs/rules-and-their-checks.md");
    let named = page
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(named_lints)
        .collect::<BTreeSet<_>>();
    let listed = listed();
    let unread = listed.difference(&named).collect::<Vec<_>>();
    let nowhere = named.difference(&listed).collect::<Vec<_>>();
    assert!(
        unread.is_empty() && nowhere.is_empty(),
        "in a list and not on the page: {unread:?}\non the page and in no list: {nowhere:?}"
    );
}

#[test]
fn a_line_names_the_lints_after_the_word_and_no_file_or_test() {
    let named = |line: &str| named_lints(line);
    assert_eq!(
        named(
            "| | Lints: `a_b`, `c`, with the root `clippy.toml` (`layers.rs` `a_test`) | build |"
        ),
        ["a_b", "c"]
    );
    assert_eq!(
        named("| R | `layers.rs`: `a_test`; the lint `host` | build |"),
        ["host"]
    );
    assert_eq!(
        named("| R | The lists and `cargo lint`; `layers.rs`: `a_lint` | build |"),
        [""; 0]
    );
}

/// The two lints of the rule, spelled so that this file names neither.
fn bool_lints() -> [String; 2] {
    [
        ["struct", "_excessive_bools"].concat(),
        ["fn_params", "_excessive_bools"].concat(),
    ]
}

/// The lints an attribute must not name: the two, and the one group of
/// Clippy that holds them (`clippy-driver rustc -W help`, its lint groups:
/// `clippy::pedantic` alone).
fn bool_lint_names() -> [String; 3] {
    let [structs, parameters] = bool_lints();
    [
        std::format!("clippy::{structs}"),
        std::format!("clippy::{parameters}"),
        ["clippy::", "pedantic"].concat(),
    ]
}

/// Whether `source` holds an `allow`, `expect` or `warn` of one of the two
/// lints or of their group, an attribute's or a `cfg_attr`'s, of an item or
/// of a crate: each switches the denied lint off or lowers it.
fn silences_a_bool_lint(source: &str) -> bool {
    let names = bool_lint_names();
    ["allow(", "expect(", "warn("].iter().any(|attribute| {
        source.match_indices(attribute).any(|(at, _)| {
            let inside = source
                .get(at..)
                .and_then(|rest| rest.split(')').next())
                .unwrap_or("");
            names.iter().any(|name| inside.contains(name.as_str()))
        })
    })
}

/// The packages outside the two lints: what is not an image's code.
fn outside_the_bool_lints(path: &str) -> bool {
    !image_code(path)
}

/// The Wi-Fi path, never deferred: every package under
/// `protocols/ieee80211`, every one whose path holds `radio/ieee80211`,
/// `oer` and a chip's own interrupt table.
fn wifi_path(path: &str) -> bool {
    path.starts_with("protocols/ieee80211/")
        || path.contains("radio/ieee80211")
        || path == "oer"
        || chip_table(path)
}

/// Whether `path` is a chip's own interrupt table, the one of the images on `oer`: the
/// family's package of that name is the mechanism every table is made by.
pub(crate) fn chip_table(path: &str) -> bool {
    matches!(
        path.split('/').collect::<Vec<_>>().as_slice(),
        ["soc", _, chip, "interrupt-table"] if *chip != "family"
    )
}

/// The two rules that know a chip's own interrupt table by its path
/// find it: a rename of the folder that the
/// rules did not follow would end them silently.
#[test]
fn the_rules_of_a_chip_s_table_find_it_and_not_the_family_s() {
    let tables = ["soc/espressif/esp32s31/interrupt-table"];
    let packages = packages(&root());
    for rule in [state_code as fn(&str) -> bool, wifi_path] {
        let found: Vec<_> = packages
            .keys()
            .map(String::as_str)
            .filter(|path| path.starts_with("soc/") && !path.contains("/radio/") && rule(path))
            .collect();
        assert_eq!(found, tables);
    }
}

/// The packages outside the Wi-Fi path and the tools not yet clean of the
/// two lints, which expect them at their crate root with the step that
/// cleans them as the reason: each with its sites of
/// `struct_excessive_bools` and of `fn_params_excessive_bools` (one Clippy
/// run on the host, the crate root's expectation of the two lints removed,
/// the lints as warnings; code built only for the chip is not counted; a
/// record, not checked) and what cleans it. An entry leaves in the change that cleans
/// its package; none is added. The list is emptied after the stand
/// campaign.
pub(crate) const DEFERRED_BOOL_LINTS: &[(&str, usize, usize, &str)] = &[
    ("soc/espressif/esp32s31/hal", 14, 6, "762/7"),
    ("soc/espressif/family/boot", 0, 12, "715/9"),
    ("soc/espressif/family/drivers/pmu", 1, 1, "715/9"),
    (
        "soc/espressif/family/drivers/usb-serial-jtag",
        1,
        0,
        "734/P5",
    ),
    ("soc/espressif/family/radio/phy", 0, 7, "762/7"),
];

/// The packages whose one `bool` parameter is a bit's value: the PAC and the
/// units (the layer tests' roles `Pac` and `Unit`), whose generated value
/// forms of a one-bit field take it. Each expects `fn_params_excessive_bools`
/// in its crate root for good.
fn bit_parameters(path: &str) -> bool {
    matches!(role(path), Some(Role::Pac | Role::Unit))
}

/// Whether `file` may expect the bool lints: the crate root of a deferred
/// package, or of a package whose `bool` parameters are bits (that lint
/// alone), by `expect` and never `allow`.
fn may_expect_a_bool_lint(file: &str, source: &str) -> bool {
    let Some(package) = file
        .strip_suffix("/src/lib.rs")
        .or_else(|| file.strip_suffix("/src/main.rs"))
    else {
        return false;
    };
    let [structs, _] = bool_lints();
    let deferred = DEFERRED_BOOL_LINTS
        .iter()
        .any(|(entry, ..)| *entry == package);
    let only_parameters = bit_parameters(package) && !source.contains(structs.as_str());
    let expected_only = !["allow(", "warn("].iter().any(|attribute| {
        source.match_indices(attribute).any(|(at, _)| {
            let inside = source
                .get(at..)
                .and_then(|rest| rest.split(')').next())
                .unwrap_or("");
            bool_lint_names()
                .iter()
                .any(|name| inside.contains(name.as_str()))
        })
    });
    (deferred || only_parameters) && expected_only
}

#[test]
fn no_source_allows_or_expects_a_bool_lint() {
    let root = root();
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    let silenced = files
        .into_iter()
        .filter_map(|file| {
            let source = std::fs::read_to_string(&file).ok()?;
            let relative = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .display()
                .to_string();
            (silences_a_bool_lint(&source) && !may_expect_a_bool_lint(&relative, &source))
                .then_some(relative)
        })
        .collect::<Vec<_>>();
    assert!(
        silenced.is_empty(),
        "the bool lints are silenced in:\n{}",
        silenced.join("\n")
    );
}

#[test]
fn only_a_crate_root_may_expect_a_bool_lint_and_only_for_its_reason() {
    let [structs, parameters] = bool_lints();
    let expect = |lint: &str| std::format!("#![expect(clippy::{lint}, reason = \"x\")]");
    let allow = |lint: &str| std::format!("#![allow(clippy::{lint})]");
    // A deferred package's root expects either lint.
    assert!(may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/lib.rs",
        &expect(&structs)
    ));
    assert!(may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/lib.rs",
        &expect(&parameters)
    ));
    // Never by `allow`, and never below the root.
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/lib.rs",
        &allow(&structs)
    ));
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/family/boot/src/model.rs",
        &expect(&structs)
    ));
    // A package whose parameters are bits expects that lint alone.
    assert!(may_expect_a_bool_lint(
        "soc/espressif/esp32s31/pac/src/lib.rs",
        &expect(&parameters)
    ));
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/esp32s31/pac/src/lib.rs",
        &expect(&structs)
    ));
    // A HAL or a driver is no exception: its parameters are not bits.
    assert!(!may_expect_a_bool_lint(
        "soc/espressif/family/radio/ieee80211/receive-list/src/lib.rs",
        &expect(&parameters)
    ));
    // A package neither deferred nor of bits expects neither.
    assert!(!may_expect_a_bool_lint(
        "protocols/network/core/src/lib.rs",
        &expect(&parameters)
    ));
}

#[test]
fn a_bool_lint_silenced_by_any_spelling_is_found() {
    let [structs, parameters] = bool_lints();
    for source in [
        std::format!("#[allow(clippy::{structs})]"),
        std::format!("#[expect(clippy::{parameters}, reason = \"x\")]"),
        std::format!("#![allow(clippy::{structs})]"),
        std::format!("#[cfg_attr(test, allow(clippy::{parameters}))]"),
        std::format!("#[expect(\n    clippy::{structs},\n    reason = \"x\"\n)]"),
        std::format!("#[warn(clippy::{structs})]"),
        ["#[allow(clippy::", "pedantic)]"].concat(),
        ["#![warn(clippy::", "pedantic)]"].concat(),
    ] {
        assert!(silences_a_bool_lint(&source), "{source}");
    }
    assert!(!silences_a_bool_lint(
        "#[allow(clippy::large_enum_variant)]"
    ));
}

/// A state is a sum: more than one `bool` field and any `bool` parameter
/// is what the two lints find.
#[test]
fn the_clippy_configuration_holds_the_rules_thresholds() {
    let config = read_toml(&root().join("clippy.toml"));
    let threshold = |key: &str| config.get(key).and_then(toml::Value::as_integer);
    assert_eq!(threshold("max-struct-bools"), Some(1));
    assert_eq!(threshold("max-fn-params-bools"), Some(0));
}

/// A row stands as long as its package's root expects one of the two lints:
/// a row that outlived it would let a new expectation in.
#[test]
fn every_deferred_package_still_expects_a_bool_lint() {
    let root = root();
    let gone = DEFERRED_BOOL_LINTS
        .iter()
        .map(|(path, ..)| *path)
        .filter(|path| {
            let source = std::fs::read_to_string(root.join(path).join("src/lib.rs"))
                .expect("a deferred package's root");
            !silences_a_bool_lint(&source)
        })
        .collect::<Vec<_>>();
    assert!(
        gone.is_empty(),
        "drop the row, its root expects neither: {gone:?}"
    );
}

#[test]
fn every_deferred_package_is_a_package_outside_the_wifi_path_and_the_tools() {
    let packages = packages(&root());
    let wrong = DEFERRED_BOOL_LINTS
        .iter()
        .map(|(path, ..)| *path)
        .filter(|path| {
            !packages.contains_key(*path) || wifi_path(path) || outside_the_bool_lints(path)
        })
        .collect::<Vec<_>>();
    assert!(
        wrong.is_empty(),
        "deferred, but no package, on the Wi-Fi path or a tool: {wrong:?}"
    );
}

#[test]
fn every_package_inherits_the_workspace_lints_and_no_more() {
    let wrong = packages(&root())
        .into_iter()
        .filter(|(_, manifest)| {
            let lints = manifest.get("lints").and_then(toml::Value::as_table);
            lints.is_none_or(|lints| {
                lints.len() != 1
                    || lints.get("workspace").and_then(toml::Value::as_bool) != Some(true)
            })
        })
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    assert!(
        wrong.is_empty(),
        "not `[lints] workspace = true` alone:\n{}",
        wrong.join("\n")
    );
}

/// Whether `file` is a Clippy configuration the checks would not read: a
/// `.clippy.toml`, which Clippy reads before a `clippy.toml` beside it.
fn clippy_config_hidden(file: &Path) -> bool {
    file.file_name().and_then(std::ffi::OsStr::to_str) == Some(".clippy.toml")
}

/// Whether a Cargo configuration names one of the two lints, a Clippy lint
/// or group after `-A` or `-W`, or `cap-lints`.
fn cargo_config_lowers_a_lint(source: &str) -> bool {
    let [structs, parameters] = bool_lints();
    source.contains(&structs)
        || source.contains(&parameters)
        || source.contains("cap-lints")
        || ["-A", "-W"].iter().any(|flag| {
            source.match_indices(flag).any(|(at, _)| {
                source.get(at + flag.len()..).is_some_and(|rest| {
                    rest.trim_start_matches([' ', '"', '\'', ','])
                        .starts_with("clippy::")
                })
            })
        })
}

#[test]
fn no_clippy_configuration_hides_and_no_cargo_configuration_lowers_a_lint() {
    let root = root();
    let mut files = Vec::new();
    every_file(&root, &mut files);
    let relative = |file: &PathBuf| {
        file.strip_prefix(&root)
            .unwrap_or(file)
            .display()
            .to_string()
    };
    let hidden = files
        .iter()
        .filter(|file| clippy_config_hidden(file))
        .map(relative)
        .collect::<Vec<_>>();
    assert!(
        hidden.is_empty(),
        "a `.clippy.toml`:\n{}",
        hidden.join("\n")
    );
    let lowering = files
        .iter()
        .filter(|file| {
            file.strip_prefix(&root)
                .is_ok_and(|file| file.starts_with(".cargo"))
        })
        .filter(|file| {
            std::fs::read_to_string(file).is_ok_and(|source| cargo_config_lowers_a_lint(&source))
        })
        .map(relative)
        .collect::<Vec<_>>();
    assert!(
        lowering.is_empty(),
        "a Cargo configuration lowers a lint:\n{}",
        lowering.join("\n")
    );
}

#[test]
fn a_hidden_or_lowering_configuration_is_found() {
    assert!(clippy_config_hidden(Path::new("/r/a/b/.clippy.toml")));
    assert!(clippy_config_hidden(Path::new("/r/.clippy.toml")));
    assert!(!clippy_config_hidden(Path::new("/r/a/clippy.toml")));
    let [structs, _] = bool_lints();
    for source in [
        std::format!("rustflags = [\"-A\", \"clippy::{structs}\"]"),
        "rustflags = [\"-W\", \"clippy::pedantic\"]".to_owned(),
        "rustflags = [\"-Wclippy::all\"]".to_owned(),
        "rustflags = [\"--cap-lints\", \"warn\"]".to_owned(),
    ] {
        assert!(cargo_config_lowers_a_lint(&source), "{source}");
    }
    assert!(!cargo_config_lowers_a_lint(
        "rustflags = [\"-C\", \"force-frame-pointers=yes\"]"
    ));
}

// ---- S8d: an attribute that silences a lint is listed --------------------

/// The lints one attribute silences, each with the attribute's `reason`
/// when it gives one: `allow(…)`, `expect(…)`, and either inside a
/// `cfg_attr` that is not for tests. `None` for any other attribute.
fn silenced_lints(attribute: &TokenStream) -> Option<Vec<(String, Option<String>)>> {
    let tokens = attribute.clone().into_iter().collect::<Vec<_>>();
    let mut silenced = Vec::new();
    match (tokens.first(), tokens.get(1)) {
        (Some(TokenTree::Ident(word)), Some(TokenTree::Group(arguments)))
            if (word == "allow" || word == "expect")
                && arguments.delimiter() == Delimiter::Parenthesis =>
        {
            silenced.extend(lint_arguments(&arguments.stream()));
        }
        (Some(TokenTree::Ident(word)), Some(TokenTree::Group(arguments)))
            if word == "cfg_attr" && arguments.delimiter() == Delimiter::Parenthesis =>
        {
            let parts = split_commas(&arguments.stream());
            let (condition, attributes) = parts.split_first()?;
            if is_test_condition(condition) {
                return None;
            }
            for attribute in attributes {
                if let Some(lints) = silenced_lints(&attribute.iter().cloned().collect()) {
                    silenced.extend(lints);
                }
            }
        }
        _ => {}
    }
    (!silenced.is_empty()).then_some(silenced)
}

/// The lints of `allow(…)`/`expect(…)`'s arguments, each with the
/// arguments' `reason`.
fn lint_arguments(arguments: &TokenStream) -> Vec<(String, Option<String>)> {
    let parts = split_commas(arguments);
    let reason = parts.iter().find_map(|part| match part.as_slice() {
        [
            TokenTree::Ident(word),
            TokenTree::Punct(equals),
            TokenTree::Literal(text),
        ] if word == "reason" && equals.as_char() == '=' => {
            // A string continued over lines (`\` at a line's end) is one line.
            let text = text.to_string();
            let text = text.trim_matches('"').split("\\\n").map(str::trim_start);
            Some(text.collect::<Vec<_>>().join(""))
        }
        _ => None,
    });
    parts
        .iter()
        .filter(|part| !matches!(part.first(), Some(TokenTree::Ident(word)) if word == "reason"))
        .map(|part| {
            let lint = part.iter().map(ToString::to_string).collect::<String>();
            (lint, reason.clone())
        })
        .collect()
}

/// The groups of lints: one of them silenced switches a list off at once.
const LINT_GROUPS: [&str; 23] = [
    "clippy::all",
    "clippy::cargo",
    "clippy::complexity",
    "clippy::correctness",
    "clippy::nursery",
    "clippy::pedantic",
    "clippy::perf",
    "clippy::restriction",
    "clippy::style",
    "clippy::suspicious",
    "deprecated_safe",
    "future_incompatible",
    "keyword_idents",
    "let_underscore",
    "nonstandard_style",
    "refining_impl_trait",
    "rust_2018_compatibility",
    "rust_2018_idioms",
    "rust_2021_compatibility",
    "rust_2024_compatibility",
    "unknown_or_malformed_diagnostic_attributes",
    "unused",
    "warnings",
];

/// Every lint an attribute silences in the code `select` takes, tests aside, with its
/// file. Outer attributes come from the walk; an inner one (`#![…]`) is a `#` token
/// followed by `!` and its bracket.
pub(crate) fn silences(select: &Select) -> Vec<(String, String)> {
    // A hit carries its lints as lines.
    fn encode(lints: Vec<(String, Option<String>)>) -> String {
        let lints: Vec<_> = lints.into_iter().map(|(lint, _)| lint).collect();
        lints.join("\n")
    }
    let inner: &Finder = &|tokens, at| {
        if !punct_at(tokens, at, '#') || !punct_at(tokens, at + 1, '!') {
            return None;
        }
        let attribute = group_at(tokens, at + 2, Delimiter::Bracket)?;
        silenced_lints(&attribute.stream()).map(encode)
    };
    let outer: &AttributeFinder = &|attribute| silenced_lints(attribute).map(encode);
    scan_hits(select, inner, outer)
        .into_iter()
        .flat_map(|(file, lints)| {
            lints
                .lines()
                .map(|lint| (file.clone(), lint.to_owned()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether the silence of `lint` lets others go unseen: a group of lints, or either lint
/// that asks a silence for its reason.
fn hides_silences(lint: &str) -> bool {
    LINT_GROUPS.contains(&lint) || lint.starts_with("clippy::allow_attributes")
}

/// Each silence says why at its site, by the compiler: `clippy::allow_attributes` and
/// `clippy::allow_attributes_without_reason`. So no code but a test's switches those two
/// off, or a group of lints at once.
#[test]
fn no_code_switches_off_a_group_or_the_lints_that_ask_for_a_reason() {
    let hiding: Vec<_> = silences(&|_| true)
        .into_iter()
        .filter(|(_, lint)| hides_silences(lint))
        .collect();
    assert!(hiding.is_empty(), "{hiding:?}");
}

#[test]
fn a_silence_that_hides_others_is_told_from_one_of_its_own_lint() {
    for hiding in [
        "clippy::restriction",
        "warnings",
        "unused",
        "clippy::allow_attributes",
        "clippy::allow_attributes_without_reason",
    ] {
        assert!(hides_silences(hiding), "{hiding}");
    }
    for own in ["clippy::panic", "dead_code", "unsafe_code"] {
        assert!(!hides_silences(own), "{own}");
    }
}

#[test]
fn a_silencing_attribute_is_found_in_each_of_its_forms() {
    let lints = |source: &str| {
        silenced_lints(&source.parse().expect("an attribute"))
            .unwrap_or_default()
            .into_iter()
            .map(|(lint, reason)| format!("{lint}|{}", reason.unwrap_or_default()))
            .collect::<Vec<_>>()
    };
    assert_eq!(lints("allow(dead_code)"), ["dead_code|"]);
    assert_eq!(
        lints("expect(clippy::cast_sign_loss, unsafe_code, reason = \"R2\")"),
        ["clippy::cast_sign_loss|R2", "unsafe_code|R2"]
    );
    assert_eq!(
        lints("cfg_attr(target_arch = \"riscv32\", allow(clippy::panic))"),
        ["clippy::panic|"]
    );
    assert!(lints("cfg_attr(test, allow(clippy::panic))").is_empty());
    assert!(lints("cfg_attr(all(test, feature = \"x\"), allow(clippy::panic))").is_empty());
    assert!(lints("deny(clippy::panic)").is_empty());
    assert!(lints("forbid(unsafe_code)").is_empty());
    assert!(lints("doc = \"allow(dead_code)\"").is_empty());
}
