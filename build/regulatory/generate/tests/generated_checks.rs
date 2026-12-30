//! The generated tables' compile-time checks, as the pinned rustc
//! (`rust-toolchain.toml`) evaluates them: a valid table builds, and an
//! empty span, an invalid country code and overlapping rules each fail
//! with E0080 and its message. rustc builds the metadata of
//! `oer-portable-values-bounded` and `-power`, the regulatory crate's dependencies, from their
//! sources, then reads the regulatory crate on its standard input, with
//! the rendered module inline, and writes only into
//! a build directory of its own below `CARGO_TARGET_TMPDIR`, the one
//! exception of the repository's test rule for a program of the pinned
//! toolchain.
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use oer_build_regulatory_generate::{Domains, domains::Country, regdb::Rule, render::render};

/// This process's own directory below the one Cargo gives this package's
/// integration tests, which its drop removes, passed or not.
struct Build(PathBuf);

impl Build {
    /// `generated-checks-<pid>`, emptied first: a directory of this name is
    /// left by an ended process whose process number this one has now.
    fn new() -> Self {
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("generated-checks-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        Self(directory)
    }

    /// The build directory of the case `name`, made.
    fn case(&self, name: &str) -> PathBuf {
        let directory = self.0.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
            && !std::thread::panicking()
        {
            panic!("remove {}: {error}", self.0.display());
        }
    }
}

/// What the regulatory crate depends on, none of which depends on another: a crate and its root.
const DEPENDENCIES: [(&str, &str); 2] = [
    (
        "oer_portable_values_bounded",
        "../../../portable/values/bounded/src/lib.rs",
    ),
    (
        "oer_portable_values_power",
        "../../../portable/values/power/src/lib.rs",
    ),
];

/// rustc's metadata check of the regulatory crate with `countries`
/// rendered as its generated module, in the build directory of the case
/// `name` of `build`. The pinned rustc is found from this package's directory.
fn compile_generated(build: &Build, name: &str, countries: &[(&str, &[Rule])]) -> Output {
    let crate_root = include_str!("../../../../protocols/radio/regulatory/src/lib.rs");
    let declaration = "include!(concat!(env!(\"OUT_DIR\"), \"/domains.rs\"));";
    assert_eq!(crate_root.matches(declaration).count(), 1);
    let source = crate_root.replacen(
        declaration,
        &render(&Domains {
            revision: "test".to_owned(),
            countries: countries
                .iter()
                .map(|(code, rules)| Country {
                    code: (*code).to_owned(),
                    rules: rules.to_vec(),
                })
                .collect(),
        })
        .unwrap(),
        1,
    );
    let directory = build.case(name);
    for (name, source) in DEPENDENCIES {
        let built = Command::new("rustc")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["--edition=2024", "--crate-type=lib", "--emit=metadata"])
            .arg(format!("--crate-name={name}"))
            .arg("--out-dir")
            .arg(&directory)
            .arg(source)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
    }
    let mut rustc = Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=oer_protocols_radio_regulatory",
            "--emit=metadata",
        ])
        .args(DEPENDENCIES.iter().flat_map(|(name, _)| {
            let built = directory.join(format!("lib{name}.rmeta"));
            ["--extern".to_owned(), format!("{name}={}", built.display())]
        }))
        .arg("--out-dir")
        .arg(&directory)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // rustc reads its whole input before it writes.
    rustc
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    rustc.wait_with_output().unwrap()
}

#[test]
fn generated_checks_accept_valid_tables_and_reject_invalid_constants() {
    let rule = Rule {
        low_khz: 1,
        high_khz: 2,
        max_bandwidth_khz: 1,
        max_eirp_mbm: 0,
        no_ir: false,
        dfs: false,
        no_outdoor: false,
    };
    let build = Build::new();
    let valid = compile_generated(&build, "valid", &[("DE", std::slice::from_ref(&rule))]);
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    let empty = Rule {
        high_khz: 1,
        ..rule.clone()
    };
    for (code, rules, message) in [
        ("DE", vec![empty], "generated rule has an empty span"),
        (
            "dE",
            vec![rule.clone()],
            "generated country code is invalid",
        ),
        ("DE", vec![rule.clone(), rule], "generated rules overlap"),
    ] {
        let rejected = compile_generated(&build, &message.replace(" ", "-"), &[(code, &rules)]);
        let error = String::from_utf8_lossy(&rejected.stderr);
        assert!(!rejected.status.success(), "{code}: {message}");
        assert!(
            error.contains("E0080") && error.contains(message),
            "{error}"
        );
    }
}
