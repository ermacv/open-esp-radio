//! The generated tables' compile-time checks, as the pinned rustc
//! (`rust-toolchain.toml`) evaluates them: a valid table builds, and an
//! empty span, an invalid country code and overlapping rules each fail
//! with E0080 and its message. rustc reads the regulatory crate on its
//! standard input, with the rendered module inline, and writes only into
//! a build directory of its own below `CARGO_TARGET_TMPDIR`, the one
//! exception of the repository's test rule for a program of the pinned
//! toolchain.
#![expect(
    clippy::float_arithmetic,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::panic,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#[path = "../src/regdb.rs"]
mod regdb;
#[path = "../src/render.rs"]
mod render;

use std::{
    io::Write as _,
    path::Path,
    process::{Command, Output, Stdio},
};

use oer_tools_test_build_directory::{Build, OnFailure};
use regdb::Rule;
use render::render;

/// rustc's metadata check of the regulatory crate with `countries`
/// rendered as its generated module, in the build directory of the case
/// `name` of `build`. The pinned rustc is found from this package's directory.
fn compile_generated(build: &Build, name: &str, countries: &[(&str, &[Rule])]) -> Output {
    let crate_root = include_str!("../../../../protocols/radio/regulatory/src/lib.rs");
    let declaration = "pub mod generated;\n";
    assert_eq!(crate_root.matches(declaration).count(), 1);
    let source = crate_root.replacen(
        declaration,
        &format!(
            "pub mod generated {{\n{}\n}}\n",
            render("test", countries).unwrap()
        ),
        1,
    );
    let directory = build.case(name);
    let mut rustc = Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=oer_protocols_radio_regulatory",
            "--emit=metadata",
        ])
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
    let build = Build::new(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        "generated-checks",
        OnFailure::Remove,
    );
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
