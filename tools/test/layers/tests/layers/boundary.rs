//! The packages that hold `unsafe`, and Miri over them.

use crate::lints::silences;
use crate::names::expected_name;
use crate::sans_io::sans_io;
use crate::tree::{crate_roots, packages, root};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeSet;

#[test]
fn compiler_imports_stay_in_the_reporter_and_its_private_bridge() {
    let manifest: toml::Value = toml::from_str(include_str!(
        "../../../../../build/image/compiler-facts/Cargo.toml"
    ))
    .expect("the compiler reporter has a manifest");
    assert_eq!(
        manifest["package"]["name"].as_str(),
        Some(expected_name("build/image/compiler-facts").as_str())
    );
    let main = include_str!("../../../../../build/image/compiler-facts/src/main.rs");
    assert!(main.contains("#![forbid(unsafe_code)]"));
    assert!(main.contains("#![feature(rustc_private)]"));
    for source in [
        main,
        include_str!("../../../../../build/image/compiler-facts/src/report.rs"),
        include_str!("../../../../../build/image/compiler-facts/build.rs"),
    ] {
        assert!(!source.contains("rustc_internal::"));
        for line in source
            .lines()
            .filter(|line| line.starts_with("extern crate rustc_"))
        {
            assert_eq!(line, "extern crate rustc_public;");
        }
    }
    let bridge = include_str!("../../../../../build/image/compiler-facts/src/bridge.rs");
    assert!(bridge.contains("extern crate rustc_driver;"));
    assert!(!bridge.contains(".layout()") && !bridge.contains("instance_mir"));
}

/// The packages below the unsafe boundary, by directory or, ending in `/`, by
/// a folder of packages. `docs/unsafe.md` says of each what its blocks argue
/// from; every other package forbids unsafe code. The owner alone adds one.
const BELOW_THE_BOUNDARY: &[&str] = &[
    "soc/espressif/esp32s31/pac",
    "soc/espressif/esp32s31/hal",
    "ip/espressif/wifi-mac/block",
    "soc/espressif/family/platform/bootstrap",
    "soc/espressif/family/contracts/layout",
    "soc/espressif/family/platform/runtime",
    "soc/espressif/family/platform/executor",
    "portable/memory/dma",
    "portable/memory/hand-over",
    "portable/memory/placement",
    "portable/memory/waker",
    "portable/machine/mmio",
    "portable/machine/riscv",
    "soc/espressif/family/interrupt-table",
    "os/process",
    "os/serial",
    "soc/espressif/esp32s31/bootstrap",
    "soc/espressif/esp32s31/drivers/psram",
    "hil/probes/",
];

/// The homes whose library's tests Miri does not run, by the boundary's
/// entry, each with why. Every other one is run by CI's `miri` job, whole or,
/// where [`PARTLY_UNDER_MIRI`] says so, in part; a new one from the day it is
/// below the boundary.
const OUTSIDE_MIRI: &[(&str, &str)] = &[
    (
        "soc/espressif/esp32s31/pac",
        "its library has no test: its one block is the chip's claim",
    ),
    (
        "os/process",
        "its tests start processes and join their pipes, which Miri does not run",
    ),
    ("os/serial", "its library has no test: it opens a port"),
    (
        "soc/espressif/esp32s31/bootstrap",
        "it is built for the chip alone",
    ),
    (
        "soc/espressif/esp32s31/drivers/psram",
        "its one block is the slice over the mapped window, which its tests do not make, and \
         they take some five minutes",
    ),
    ("hil/probes/", "a probe is built for the chip alone"),
];

/// The homes of whose library Miri runs some modules' tests alone, by the
/// boundary's entry, each with why. The modules are every one that holds
/// `unsafe` (`the_modules_miri_runs_are_those_that_hold_unsafe`).
const PARTLY_UNDER_MIRI: &[(&str, &[&str], &str)] = &[
    (
        "soc/espressif/esp32s31/hal",
        &[
            "radio::partitions::",
            "system::platform::interrupt_controller::",
        ],
        "its other tests run safe code over the register journal, up to a minute each",
    ),
    (
        "ip/espressif/wifi-mac/block",
        &["receive::"],
        "its other tests run safe code over the register journal",
    ),
];

/// The packages, by name, of whose tests Miri runs a part, and the modules.
fn miri_parts() -> Vec<(String, &'static [&'static str])> {
    packages(&root())
        .into_iter()
        .filter_map(|(path, manifest)| {
            let (_, modules, _) = PARTLY_UNDER_MIRI
                .iter()
                .find(|(entry, ..)| *entry == path)?;
            let name = manifest.get("package")?.get("name")?.as_str()?;
            Some((name.to_owned(), *modules))
        })
        .collect()
}

/// The path of the module in the file `below` of a package's `src/`.
fn module_of(below: &str) -> String {
    let path = below.strip_suffix(".rs").unwrap_or(below);
    let path = path.strip_suffix("/mod").unwrap_or(path);
    format!("{}::", path.replace('/', "::"))
}

/// The modules of `entry` that hold `unsafe`, and are in none of `modules`;
/// then those of `modules` that hold none.
fn parts_that_differ(
    silenced: &[(&str, &str)],
    entry: &str,
    modules: &[&str],
) -> (Vec<String>, Vec<String>) {
    let source = format!("{entry}/src/");
    let holding: Vec<_> = silenced
        .iter()
        .filter(|(_, lint)| *lint == "unsafe_code")
        .filter_map(|(file, _)| Some(module_of(file.strip_prefix(&source)?)))
        .collect();
    let missing = holding
        .iter()
        .filter(|held| !modules.iter().any(|module| held.starts_with(module)))
        .cloned()
        .collect();
    let empty = modules
        .iter()
        .filter(|module| !holding.iter().any(|held| held.starts_with(**module)))
        .map(|module| (*module).to_owned())
        .collect();
    (missing, empty)
}

#[test]
fn the_modules_miri_runs_are_those_that_hold_unsafe() {
    let silenced = silences(&|path| {
        PARTLY_UNDER_MIRI
            .iter()
            .any(|(entry, ..)| path.starts_with(entry))
    });
    let silenced: Vec<_> = silenced
        .iter()
        .map(|(file, lint)| (file.as_str(), lint.as_str()))
        .collect();
    for (entry, modules, why) in PARTLY_UNDER_MIRI {
        assert!(BELOW_THE_BOUNDARY.contains(entry), "{entry}");
        assert!(!OUTSIDE_MIRI.iter().any(|(outside, _)| outside == entry));
        assert!(!why.is_empty());
        assert_eq!(
            parts_that_differ(&silenced, entry, modules),
            (Vec::new(), Vec::new()),
            "{entry}: holds `unsafe` and is not run, then run and holds none"
        );
    }
    let silenced = [
        ("a/b/src/c/d.rs", "unsafe_code"),
        ("a/b/src/e/mod.rs", "unsafe_code"),
        ("a/b/src/f.rs", "clippy::panic"),
        ("a/bc/src/g.rs", "unsafe_code"),
    ];
    let of = |modules: &[&str]| parts_that_differ(&silenced, "a/b", modules);
    assert_eq!(of(&["c::", "e::"]), (vec![], vec![]));
    assert_eq!(of(&["c::"]), (vec!["e::".to_owned()], vec![]));
    assert_eq!(of(&["c::", "e::", "f::"]), (vec![], vec!["f::".to_owned()]));
}

/// The packages, by name, whose tests Miri runs whole: those below the
/// boundary that [`OUTSIDE_MIRI`] and [`PARTLY_UNDER_MIRI`] do not name.
fn miri_packages() -> Vec<String> {
    packages(&root())
        .into_iter()
        .filter(|(path, _)| {
            below_the_boundary(path)
                && !PARTLY_UNDER_MIRI.iter().any(|(entry, ..)| path == entry)
                && !OUTSIDE_MIRI.iter().any(|(entry, _)| {
                    path == entry || path.starts_with(entry) && entry.ends_with('/')
                })
        })
        .filter_map(|(_, manifest)| {
            Some(manifest.get("package")?.get("name")?.as_str()?.to_owned())
        })
        .collect()
}

#[test]
fn every_home_outside_miri_is_a_home_and_some_are_inside() {
    for (entry, why) in OUTSIDE_MIRI {
        assert!(
            BELOW_THE_BOUNDARY.contains(entry),
            "{entry} is not below the boundary: its entry goes"
        );
        assert!(!why.is_empty());
    }
    let packages = miri_packages();
    for home in ["oer-portable-memory-dma", "oer-portable-memory-placement"] {
        assert!(packages.iter().any(|package| package == home), "{home}");
    }
}

/// CI's `miri` job reads what this prints: a line `miri: <package>` each, and
/// `miri-part: <package> <modules>` for one that is run in part.
#[test]
#[ignore = "prints the packages whose tests CI runs under Miri"]
fn print_the_packages_miri_runs() {
    for package in miri_packages() {
        std::println!("miri: {package}");
    }
    for (package, modules) in miri_parts() {
        std::println!("miri-part: {package} {}", modules.join(" "));
    }
}

pub(crate) fn below_the_boundary(package: &str) -> bool {
    BELOW_THE_BOUNDARY
        .iter()
        .any(|entry| match entry.strip_suffix('/') {
            Some(domain) => package.starts_with(entry) || package == domain,
            None => package == *entry,
        })
}

/// The packages the page on `unsafe` lists as holding it.
fn listed_homes(page: &str) -> BTreeSet<&str> {
    page.lines()
        .skip_while(|line| *line != "| Directory | What its blocks argue from |")
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| Some(line.strip_prefix("| `")?.split_once('`')?.0))
        .collect()
}

/// `CLAUDE.md` hands the list of the packages that hold `unsafe` to
/// `docs/unsafe.md`: the page and the boundary are one list.
#[test]
fn the_page_on_unsafe_lists_the_packages_that_hold_it() {
    let page = include_str!("../../../../../docs/unsafe.md");
    assert_eq!(
        listed_homes(page),
        BELOW_THE_BOUNDARY.iter().copied().collect::<BTreeSet<_>>()
    );
    assert_eq!(
        listed_homes(
            "| Directory | What its blocks argue from |\n| --- | --- |\n| `a/b` | x |\n| `c/` | y |\n\n| `d` | z |\n"
        ),
        BTreeSet::from(["a/b", "c/"])
    );
    assert!(listed_homes("| Directory | Holds |\n| --- | --- |\n| `a/b` | x |\n").is_empty());
}

#[test]
fn the_boundary_is_named_by_package_or_domain() {
    for package in [
        "soc/espressif/esp32s31/hal",
        "soc/espressif/family/platform/runtime",
        "os/serial",
        "hil/probes/esp32s31-case-c-sender",
    ] {
        assert!(below_the_boundary(package), "{package}");
    }
    for package in [
        "soc/espressif/esp32s31/drivers/radio/ieee80211",
        "soc/espressif/esp32s31/drivers/radio/phy",
        "portable/records/trace",
        "portable/memory/hot",
        "portable/interrupt-table",
        "os/files",
        "board/host-link",
        "examples/example",
        "hil/images/aes",
        "lab/fixture",
    ] {
        assert!(!below_the_boundary(package), "{package}");
    }
}

// Inspect unconditional inner attributes only: comments, strings, nested modules
// and cfg_attr(test, ...) must not establish a production crate policy.
fn root_lint(source: &str, level: &str, lint: &str) -> bool {
    let tokens = source
        .parse::<TokenStream>()
        .expect("Rust root tokenizes")
        .into_iter()
        .collect::<Vec<_>>();
    tokens.windows(3).any(|window| {
        let [
            TokenTree::Punct(hash),
            TokenTree::Punct(bang),
            TokenTree::Group(attribute),
        ] = window
        else {
            return false;
        };
        if hash.as_char() != '#'
            || bang.as_char() != '!'
            || attribute.delimiter() != Delimiter::Bracket
        {
            return false;
        }
        let mut parts = attribute.stream().into_iter();
        let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) =
            (parts.next(), parts.next())
        else {
            return false;
        };
        name == level
            && arguments.delimiter() == Delimiter::Parenthesis
            && arguments
                .stream()
                .to_string()
                .split(',')
                .any(|argument| argument.split_whitespace().collect::<String>() == lint)
    })
}

#[test]
fn every_crate_above_the_unsafe_boundary_forbids_unsafe_code() {
    let root = root();
    let mut missing = Vec::new();
    for (package, manifest) in packages(&root) {
        if below_the_boundary(&package) && !sans_io(&manifest) {
            continue;
        }
        let roots = crate_roots(&root.join(&package), &manifest);
        assert!(!roots.is_empty(), "{package}: no library or binary roots");
        for path in roots {
            let source = std::fs::read_to_string(&path).expect("crate root");
            if !root_lint(&source, "forbid", "unsafe_code") {
                missing.push(
                    path.strip_prefix(&root)
                        .expect("root is below repository")
                        .display()
                        .to_string(),
                );
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing #![forbid(unsafe_code)]:\n{}",
        missing.join("\n")
    );
}

#[test]
fn root_policy_is_an_unconditional_inner_attribute() {
    assert!(root_lint(
        "#![forbid(unused, unsafe_code)]",
        "forbid",
        "unsafe_code"
    ));
    assert!(root_lint(
        "#![deny(clippy::disallowed_methods)]",
        "deny",
        "clippy::disallowed_methods"
    ));
    for source in [
        "// #![forbid(unsafe_code)]",
        "const DOC: &str = \"#![forbid(unsafe_code)]\";",
        "mod nested { #![forbid(unsafe_code)] }",
        "#![cfg_attr(test, forbid(unsafe_code))]",
        "#[forbid(unsafe_code)] fn f() {}",
    ] {
        assert!(!root_lint(source, "forbid", "unsafe_code"));
    }
}
