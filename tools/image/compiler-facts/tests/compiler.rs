#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! The package's own driver runs the pinned compiler on each fixture. Its
//! source is held in memory (a memfd the compiler reads by its
//! `/proc/<pid>/fd` path). The compiler starts at the checkout's root and
//! writes only its output, into a build directory of this process under
//! `CARGO_TARGET_TMPDIR`, where a later compile of the same test reads it
//! (the rlib through `--extern`).
use std::{
    collections::BTreeSet,
    io::Write as _,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;

const TARGET: &str = "riscv32imafc-unknown-none-elf";
const DRIVER: &str = env!("CARGO_BIN_EXE_oer-tools-image-compiler-facts");

/// The build directory `large-values-<name>-<pid>` of this process, below
/// the one Cargo gives this package's integration tests, emptied first (an
/// ended process of this number may have left it); its drop removes it.
struct Build(PathBuf);

impl Build {
    fn new(name: &str) -> Self {
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("large-values-{name}-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        std::fs::create_dir_all(&directory).expect("the build directory is made");
        Self(directory)
    }
}

impl std::ops::Deref for Build {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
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

/// `bytes` held in memory, and the path another process reads them by.
fn held(name: &str, bytes: &[u8]) -> (std::fs::File, PathBuf) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).expect("a memfd"),
    );
    memory.write_all(bytes).expect("the memfd holds the bytes");
    let path = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        memory.as_raw_fd()
    ));
    (memory, path)
}

/// The report of the crate `name` of `source`, compiled into `directory`.
/// The crate stands for this package: the driver reports a crate of the
/// workspace it is handed, named by its manifest, and the manifest is this
/// package's own, only named.
fn compile(directory: &Path, source: &str, name: &str, extra: &[&str]) -> Value {
    let (_source, source_path) = held(name, source.as_bytes());
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = package
        .join("Cargo.toml")
        .canonicalize()
        .expect("the package has its manifest");
    let output = Command::new(DRIVER)
        .current_dir(package.join("../../.."))
        .arg("rustc")
        .arg(&source_path)
        .arg(format!(
            "--remap-path-prefix={}={name}.rs",
            source_path.display()
        ))
        .args(["--crate-name", name, "--crate-type=lib", "--edition=2024"])
        .args(["--target", TARGET, "--emit=link", "--out-dir"])
        .arg(directory)
        .args([
            "-Copt-level=3",
            "-Cpanic=abort",
            "-Ccodegen-units=16",
            "-Alarge-assignments",
        ])
        .args(extra)
        .env("OER_LARGE_VALUES_TARGET", TARGET)
        .env("OER_LARGE_VALUES_LIMIT", "4096")
        .env("CARGO_MANIFEST_DIR", package)
        .env(
            "OER_LARGE_VALUES_WORKSPACE",
            serde_json::to_string(&[manifest]).expect("compiler fixture data is valid"),
        )
        .env("OER_LARGE_VALUES_DRIVER_ID", "fixture")
        .output()
        .expect("compiler fixture data is valid");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(
        &std::fs::read(directory.join(format!("{name}.large-values.json")))
            .expect("compiler fixture data is valid"),
    )
    .expect("compiler fixture data is valid")
}

#[test]
fn reports_concrete_values_and_call_operands_with_source_locations() {
    let directory = Build::new("values");
    let source = include_str!("fixtures/values.rs");
    let report = compile(&directory, source, "values", &[]);
    assert_eq!(report["errors"], serde_json::json!([]));
    let records = report["records"]
        .as_array()
        .expect("compiler fixture data is valid");
    for (function, role) in [
        ("local", "local"),
        ("consume_copy", "argument"),
        ("consume_move", "argument"),
        ("direct_copy", "call-copy"),
        ("direct_move", "call-move"),
        ("indirect_copy", "call-copy"),
        ("indirect_move", "call-move"),
        ("return_value", "return"),
        ("call_destination", "local"),
    ] {
        assert!(
            records.iter().any(|record| {
                record["instance"]
                    .as_str()
                    .expect("compiler fixture data is valid")
                    .ends_with(&format!("::{function}"))
                    && record["role"] == role
                    && record["bytes"] == 8192
            }),
            "missing {function}/{role}: {report:#}"
        );
    }
    assert!(records.iter().any(|record| {
        record["instance"]
            .as_str()
            .expect("compiler fixture data is valid")
            .contains("generic::<values::CopyBig>")
            && record["bytes"] == 8192
    }));
    assert!(records.iter().any(|record| {
        record["ty"]
            .as_str()
            .expect("compiler fixture data is valid")
            .contains("future")
            && record["bytes"]
                .as_u64()
                .expect("compiler fixture data is valid")
                > 8192
    }));
    for record in records {
        let name = record["instance"]
            .as_str()
            .expect("compiler fixture data is valid");
        assert!(!name.ends_with("::static_reference") && !name.ends_with("::at_limit"));
        assert!(
            record["span"]
                .as_str()
                .expect("compiler fixture data is valid")
                .contains("values.rs:")
        );
    }
    let mut seen = BTreeSet::new();
    assert!(records.iter().all(|record| seen.insert(record.to_string())));
    let macro_line = source
        .lines()
        .position(|line| line.contains("large_local!();"))
        .expect("compiler fixture data is valid")
        + 1;
    assert!(
        records
            .iter()
            .filter(|record| record["instance"]
                .as_str()
                .expect("compiler fixture data is valid")
                .ends_with("::macro_local"))
            .all(|record| record["span"]
                .as_str()
                .expect("compiler fixture data is valid")
                .contains(&format!("values.rs:{macro_line}:")))
    );
}

#[test]
fn sees_a_capped_foreign_generic_instantiated_by_a_workspace_crate() {
    let directory = Build::new("capped-foreign-generic");
    let source = "#![no_std]\n#[inline(never)] pub fn generic<T: Copy>(x: &T) { let y = *x; core::hint::black_box(&y); }";
    let report = compile(&directory, source, "foreign", &["--cap-lints=allow"]);
    assert!(
        report["records"]
            .as_array()
            .expect("compiler fixture data is valid")
            .is_empty()
    );
    let external = format!("foreign={}", directory.join("libforeign.rlib").display());
    let report = compile(
        &directory,
        "#![no_std]\n#[inline(never)] pub fn caller(value: &[u8; 8192]) { foreign::generic(value); }",
        "consumer",
        &["--extern", &external],
    );
    assert!(
        report["records"]
            .as_array()
            .expect("compiler fixture data is valid")
            .iter()
            .any(|record| {
                record["instance"] == "foreign::generic::<[u8; 8192]>" && record["bytes"] == 8192
            }),
        "{report:#}"
    );
}

#[test]
fn imported_constructor_arguments_and_returns_need_no_exported_mir_body() {
    let directory = Build::new("imported-constructor");
    compile(
        &directory,
        "#![no_std]\npub enum Envelope<T> { Item(T) }",
        "foreign",
        &["--cap-lints=allow"],
    );
    let external = format!("foreign={}", directory.join("libforeign.rlib").display());
    let report = compile(
        &directory,
        "#![no_std]\n#[inline(never)] pub fn constructor() -> fn([u8;8192])->foreign::Envelope<[u8;8192]> { foreign::Envelope::Item }",
        "consumer",
        &["--extern", &external],
    );
    assert_eq!(report["errors"], serde_json::json!([]));
    assert!(
        !report["bodies_unavailable"]
            .as_array()
            .expect("signature-only instances")
            .is_empty()
    );
    let records = report["records"].as_array().expect("records");
    for role in ["argument", "return"] {
        assert!(
            records.iter().any(|record| record["role"] == role
                && record["bytes"] == 8192
                && record["instance"]
                    .as_str()
                    .expect("instance")
                    .contains("foreign::Envelope::<[u8; 8192]>::Item")),
            "{report:#}"
        );
    }
}
