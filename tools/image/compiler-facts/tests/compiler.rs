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

/// The large-values report of the crate `name` of `source`, compiled into
/// `directory`.
fn compile(directory: &Path, source: &str, name: &str, extra: &[&str]) -> Value {
    build(directory, source, name, extra);
    report(directory, &format!("{name}.large-values.json"))
}

/// The taken-address sidecar of the crate `name` of `source`, compiled into
/// `directory`.
fn taken(directory: &Path, source: &str, name: &str) -> Value {
    build(directory, source, name, &[]);
    report(directory, &format!("{name}.taken.json"))
}

fn report(directory: &Path, file: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(directory.join(file)).expect("compiler fixture data is valid"),
    )
    .expect("compiler fixture data is valid")
}

/// Compile the crate `name` of `source` into `directory`. The crate stands
/// for this package: the driver reports a crate of the workspace it is
/// handed, named by its manifest, and the manifest is this package's own,
/// only named.
fn build(directory: &Path, source: &str, name: &str, extra: &[&str]) {
    build_in(directory, source, name, extra, Membership::Workspace, "lib");
}

/// Whether the compiled crate stands for a crate of the workspace.
#[derive(Clone, Copy)]
enum Membership {
    Workspace,
    Outside,
}

fn build_in(
    directory: &Path,
    source: &str,
    name: &str,
    extra: &[&str],
    member: Membership,
    crate_type: &str,
) {
    let (_source, source_path) = held(name, source.as_bytes());
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = package
        .join("Cargo.toml")
        .canonicalize()
        .expect("the package has its manifest");
    let workspace = match member {
        Membership::Workspace => vec![manifest],
        Membership::Outside => Vec::new(),
    };
    let output = Command::new(DRIVER)
        .current_dir(package.join("../../.."))
        .arg("rustc")
        .arg(&source_path)
        .arg(format!(
            "--remap-path-prefix={}={name}.rs",
            source_path.display()
        ))
        .args([
            "--crate-name",
            name,
            "--crate-type",
            crate_type,
            "--edition=2024",
        ])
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
            serde_json::to_string(&workspace).expect("compiler fixture data is valid"),
        )
        .env("OER_LARGE_VALUES_DRIVER_ID", "fixture")
        .output()
        .expect("compiler fixture data is valid");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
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

/// The entries of a sidecar's list `list` as (the named field's text, the
/// form, the class).
fn entries(report: &Value, list: &str, field: &str) -> Vec<(String, String, Value)> {
    report[list]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|entry| {
            (
                entry[field]
                    .as_str()
                    .expect("compiler fixture data is valid")
                    .into(),
                entry["form"].as_str().unwrap_or_default().into(),
                entry["class"].clone(),
            )
        })
        .collect()
}

/// Whether a v0 symbol names the item `name` (its last identifier).
fn names(symbol: &str, name: &str) -> bool {
    symbol.ends_with(&format!("{}{name}", name.len()))
}

fn pointer(signature: &str) -> Value {
    serde_json::json!({"kind": "pointer", "signature": signature})
}

#[test]
fn a_taken_address_has_its_form_and_its_class_by_the_language_types() {
    let directory = Build::new("taken-targets");
    let report = taken(&directory, include_str!("fixtures/taken.rs"), "taken");
    assert_eq!(report["errors"], serde_json::json!([]), "{report:#}");
    let targets = entries(&report, "targets", "symbol");
    let method = serde_json::json!({"kind": "method", "method": "taken::Speak::speak"});
    let drop = serde_json::json!({"kind": "drop", "object": "dyn taken::Speak"});
    for (symbol, form, class) in [
        // A lifetime and `unsafe` are not a class of their own.
        ("plain", "reify", pointer("fn(&u32) -> u32")),
        ("unsafe_one", "reify", pointer("fn(&u32) -> u32")),
        // The ABI is.
        ("c_abi", "reify", pointer("extern \"C\" fn(u32) -> u32")),
        ("c_abi", "constant", pointer("extern \"C\" fn(u32) -> u32")),
        ("plain", "static", pointer("fn(&u32) -> u32")),
        ("closure0", "closure", pointer("fn(u32) -> u32")),
        // A vtable's method entry is the trait's method; its drop the object.
        ("speak", "vtable", method.clone()),
    ] {
        assert!(
            targets.iter().any(|(taken, taken_form, taken_class)| {
                taken.contains(symbol) && taken_form == form && *taken_class == class
            }),
            "missing {symbol} {form} {class}: {report:#}"
        );
    }
    assert!(
        targets
            .iter()
            .any(|(symbol, form, class)| symbol.contains("drop_glue")
                && symbol.contains("4Loud")
                && form == "vtable"
                && *class == drop),
        "{report:#}"
    );
    // A type that needs no drop has none in its vtable.
    assert!(
        !targets
            .iter()
            .any(|(symbol, _, _)| symbol.contains("drop_glue") && symbol.contains("5Quiet")),
        "{report:#}"
    );
    // A coercion of a pointer to `unsafe` takes no address.
    let by = entries(&report, "targets", "by");
    assert!(!by.iter().any(|(by, _, _)| names(by, "coerce_unsafe")));
    let statics: BTreeSet<_> = by.iter().map(|(by, _, _)| by.as_str()).collect();
    assert!(statics.contains("static taken::TABLE"), "{report:#}");
    assert!(statics.contains("static taken::OBJECT"), "{report:#}");
}

#[test]
fn an_indirect_call_has_its_class_by_its_mechanism() {
    let directory = Build::new("taken-calls");
    let report = taken(&directory, include_str!("fixtures/taken.rs"), "taken");
    let calls = entries(&report, "calls", "instance");
    for (instance, class) in [
        ("call_pointer", pointer("fn(&u32) -> u32")),
        ("call_unsafe_pointer", pointer("fn(&u32) -> u32")),
        (
            "call_virtual",
            serde_json::json!({"kind": "method", "method": "taken::Speak::speak"}),
        ),
        (
            "drop_object",
            serde_json::json!({"kind": "drop", "object": "dyn taken::Speak"}),
        ),
    ] {
        assert!(
            calls
                .iter()
                .any(|(called, _, called_class)| names(called, instance) && *called_class == class),
            "missing {instance} {class}: {report:#}"
        );
    }
}

#[test]
fn each_forging_form_is_refused_with_its_instance_and_the_erasing_and_retyping_ones_are_not() {
    let directory = Build::new("taken-refusals");
    let report = taken(&directory, include_str!("fixtures/taken.rs"), "taken");
    let refusals: BTreeSet<(String, String)> = report["refusals"]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|refusal| {
            let instance = refusal["instance"]
                .as_str()
                .expect("compiler fixture data is valid");
            let function = [
                "forge_cast",
                "forge_transmute",
                "pun",
                "erase",
                "same_class",
                "first",
                "retype_transmute",
                "retype_cast",
            ]
            .into_iter()
            .find(|name| names(instance, name))
            .unwrap_or(instance);
            (
                function.into(),
                refusal["form"]
                    .as_str()
                    .expect("compiler fixture data is valid")
                    .into(),
            )
        })
        .collect();
    assert_eq!(
        refusals,
        BTreeSet::from([
            ("forge_cast".into(), "pointer-cast".into()),
            ("forge_transmute".into(), "transmute".into()),
            ("pun".into(), "union".into()),
        ]),
        "{report:#}"
    );
}

#[test]
fn a_crate_outside_the_workspace_has_its_taken_sidecar_and_no_large_values_report() {
    let directory = Build::new("taken-outside");
    build_in(
        &directory,
        include_str!("fixtures/taken.rs"),
        "outside",
        &[],
        Membership::Outside,
        "lib",
    );
    let report = report(&directory, "outside.taken.json");
    assert_eq!(report["crate_name"], "outside");
    assert!(
        !report["targets"]
            .as_array()
            .expect("compiler fixture data is valid")
            .is_empty()
    );
    assert!(!directory.join("outside.large-values.json").exists());
}

#[test]
fn a_function_pointer_given_another_class_is_an_edge_between_the_classes() {
    let directory = Build::new("taken-retypings");
    let report = taken(&directory, include_str!("fixtures/taken.rs"), "taken");
    let retypings: BTreeSet<String> = report["retypings"]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|retyping| {
            let instance = retyping["instance"]
                .as_str()
                .expect("compiler fixture data is valid");
            let function = ["retype_transmute", "retype_cast"]
                .into_iter()
                .find(|name| names(instance, name))
                .unwrap_or(instance);
            assert_eq!(retyping["from"], pointer("fn(u32)"), "{report:#}");
            assert_eq!(retyping["to"], pointer("fn(u64)"), "{report:#}");
            function.into()
        })
        .collect();
    // A transmute and a pointer cast between two function pointer types;
    // a change of lifetime alone (`same_class`) is no edge.
    assert_eq!(
        retypings,
        BTreeSet::from(["retype_transmute".into(), "retype_cast".into()]),
        "{report:#}"
    );
}

/// The `(caller, callee)` pairs of a sidecar's edges.
fn edges(report: &Value) -> Vec<(String, String)> {
    report["edges"]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|edge| {
            (
                edge["caller"].as_str().unwrap_or_default().into(),
                edge["callee"].as_str().unwrap_or_default().into(),
            )
        })
        .collect()
}

#[test]
fn a_direct_call_is_an_edge_and_a_callee_without_a_body_is_listed_by_kind() {
    let directory = Build::new("taken-edges");
    let report = taken(&directory, include_str!("fixtures/taken.rs"), "taken");
    assert_eq!(report["errors"], serde_json::json!([]), "{report:#}");
    let edges = edges(&report);
    assert!(
        edges
            .iter()
            .any(|(caller, callee)| names(caller, "calls_direct") && names(callee, "plain")),
        "{report:#}"
    );
    let bodiless: Vec<(String, String)> = report["bodiless"]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|entry| {
            (
                entry["symbol"].as_str().unwrap_or_default().into(),
                entry["kind"].as_str().unwrap_or_default().into(),
            )
        })
        .collect();
    for (symbol, kind) in [
        ("external", "foreign"),
        ("4Some0", "constructor"),
        ("9panic_fmt", "item"),
    ] {
        assert!(
            bodiless
                .iter()
                .any(|(listed, listed_kind)| listed.contains(symbol) && listed_kind == kind),
            "missing {symbol} {kind}: {report:#}"
        );
        // The call to it is an edge.
        assert!(
            edges.iter().any(|(_, callee)| callee.contains(symbol)),
            "{report:#}"
        );
    }
    // The prebuilt crates are named by the archives the link takes.
    let sysroot: Vec<(String, String)> = report["sysroot_crates"]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap_or_default().into(),
                entry["rlib"].as_str().unwrap_or_default().into(),
            )
        })
        .collect();
    for name in ["core", "compiler_builtins"] {
        assert!(
            sysroot.iter().any(|(listed, rlib)| listed == name
                && rlib.contains(&format!("/lib{name}-"))
                && rlib.ends_with(".rlib")),
            "{report:#}"
        );
    }
    // A callee without a body is no instance read.
    assert!(
        !report["instances"]
            .as_array()
            .expect("compiler fixture data is valid")
            .iter()
            .any(|read| read["symbol"] == "external"),
        "{report:#}"
    );
}

#[test]
fn a_callee_with_a_body_no_crate_generates_is_read_as_not_generated() {
    let directory = Build::new("taken-not-generated");
    let report = taken(&directory, include_str!("fixtures/taken.rs"), "taken");
    let reads: Vec<(String, String)> = report["instances"]
        .as_array()
        .expect("compiler fixture data is valid")
        .iter()
        .map(|read| {
            (
                read["symbol"].as_str().unwrap_or_default().into(),
                read["generated"].as_str().unwrap_or_default().into(),
            )
        })
        .collect();
    let generation = |name: &str| {
        reads
            .iter()
            .find(|(symbol, _)| names(symbol, name))
            .map(|(_, generated)| generated.clone())
    };
    assert_eq!(generation("plain").as_deref(), Some("generated"));
    // `from_raw_parts::<u32>`'s precondition check, behind the UB checks.
    assert_eq!(
        generation("precondition_check").as_deref(),
        Some("not-generated"),
        "{report:#}"
    );
    // Its own callees are read in turn: an edge from it, to a body or not.
    assert!(
        edges(&report)
            .iter()
            .any(|(caller, _)| names(caller, "precondition_check")),
        "{report:#}"
    );
}

#[test]
fn a_sidecar_names_its_crate_hash_and_a_link_lists_every_crate_it_holds() {
    let directory = Build::new("taken-link");
    build(
        &directory,
        "#![no_std]\n#[inline(never)] pub fn leaf(x: u32) -> u32 { x.wrapping_add(1) }",
        "leaf",
        &[],
    );
    let leaf: oer_tools_image_taken::Sidecar = read(&directory, "leaf.taken.json");
    let hash = leaf
        .crate_hash
        .expect("a library's sidecar names its crate's hash");
    assert!(!hash.is_empty());
    // A library links nothing: it has no list.
    assert!(!directory.join("leaf.taken-link.json").exists());
    let external = format!("leaf={}", directory.join("libleaf.rlib").display());
    build_in(
        &directory,
        "#![no_std]\n#![no_main]\n#[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }\n#[unsafe(no_mangle)] pub extern \"C\" fn entry(x: u32) -> u32 { leaf::leaf(x) }",
        "image",
        &["--extern", &external, "-Clink-arg=--entry=entry"],
        Membership::Workspace,
        "bin",
    );
    let image: oer_tools_image_taken::Sidecar = read(&directory, "image.taken.json");
    let list: oer_tools_image_taken::List = read(&directory, "image.taken-link.json");
    use oer_tools_image_taken::Source;
    // The link's own crate comes first, with its own sidecar, written in
    // the same session: a binary has no hash to check it by.
    let own = &list.crates[0];
    assert_eq!(own.name, "image");
    assert_eq!(own.hash, None);
    assert_eq!(image.crate_hash, None);
    assert_eq!(
        own.source,
        Source::Sidecar {
            path: directory.join("image.taken.json")
        }
    );
    // A crate it loads has the sidecar beside its archive, named with the
    // hash that sidecar records.
    let leaf = list
        .crates
        .iter()
        .find(|linked| linked.name == "leaf")
        .expect("the link holds `leaf`");
    assert_eq!(leaf.hash.as_deref(), Some(hash.as_str()));
    assert_eq!(
        leaf.source,
        Source::Sidecar {
            path: directory.join("leaf.taken.json")
        }
    );
    // The toolchain's crates are named by their archives.
    let core = list
        .crates
        .iter()
        .find(|linked| linked.name == "core")
        .expect("the link holds `core`");
    assert!(
        matches!(&core.source, Source::Archive { path } if path.extension().is_some_and(|extension| extension == "rlib")),
        "{core:?}"
    );
}

/// The file `file` of `directory`, read by the format's type.
fn read<T: serde::de::DeserializeOwned>(directory: &Path, file: &str) -> T {
    serde_json::from_slice(
        &std::fs::read(directory.join(file)).expect("compiler fixture data is valid"),
    )
    .expect("compiler fixture data is valid")
}
