#![cfg(not(target_os = "none"))]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![forbid(unsafe_code)]

use oer_tools_test_ui_cases::BuildIn;
use std::{fs, path::Path, process::Command};

// Both the policy and the ABI are checked through an external expansion:
// callers can forbid unsafe, but a direct constructor still needs a lint waiver.
#[test]
fn safe_table_exports_resolve_transitive_paths_and_restrict_token_construction() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch_root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(scratch_root).unwrap();
    let scratch = tempfile::tempdir_in(scratch_root).unwrap();
    let memory = manifest
        .join("../../../../portable/memory/placement")
        .canonicalize()
        .unwrap();
    // Macro expansions must resolve oer-portable-machine-riscv through interrupt-table, without
    // requiring the consumer to declare that transitive dependency.
    fs::write(
        scratch.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"interrupt-exports\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[lib]\npath = \"case.rs\"\n[dependencies]\noer-soc-espressif-family-interrupt-table = {{ path = {manifest:?} }}\noer-portable-memory-placement = {{ path = {memory:?} }}\n"
        ),
    )
    .unwrap();
    // Keep every dependency resolution from the pinned workspace lock.
    // Only the isolated root package itself is added to the copied lock.
    let mut lock = fs::read_to_string(manifest.join("../../../../Cargo.lock")).unwrap();
    lock.push_str(
        r#"
[[package]]
name = "interrupt-exports"
version = "0.0.0"
dependencies = ["oer-soc-espressif-family-interrupt-table", "oer-portable-memory-placement"]
"#,
    );
    fs::write(scratch.path().join("Cargo.lock"), &lock).unwrap();
    // Cargo prunes workspace-only packages for the isolated root. Verify
    // that this normalization preserves every resolved dependency identity,
    // then forbid any further lock changes in every compiler invocation.
    let normalized = Command::new("cargo")
        .args([
            "metadata",
            "--offline",
            "--format-version=1",
            "--manifest-path",
        ])
        .arg(scratch.path().join("Cargo.toml"))
        .build_dir_in(&scratch.path().join("build"))
        .output()
        .unwrap();
    assert!(
        normalized.status.success(),
        "{}",
        String::from_utf8_lossy(&normalized.stderr)
    );
    let identities = |text: &str| -> Vec<String> {
        text.split("\n[[package]]\n")
            .skip(1)
            .map(|package| {
                package
                    .lines()
                    .filter(|line| {
                        ["name =", "version =", "source =", "checksum ="]
                            .iter()
                            .any(|key| line.starts_with(key))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect()
    };
    let pinned = identities(&lock);
    let normalized = fs::read_to_string(scratch.path().join("Cargo.lock")).unwrap();
    for identity in identities(&normalized) {
        assert!(
            pinned.contains(&identity),
            "dependency changed from workspace lock: {identity}"
        );
    }
    let source = r#"#![forbid(unsafe_code)]
oer_soc_espressif_family_interrupt_table::__fake_parts!();
oer_soc_espressif_family_interrupt_table::__fake_controller!();
pub fn on_timer(_: &mut TimerIrq) {}
oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: FAKE_LINES,
    handler_attributes: [#[inline(never)]];
    contexts { executor: 2; hardware: 3; }
    radio: RadioToken = RadioIrq => OnExecutor, line 17, context executor, hart 0, Executor;
    timer: TimerToken = TimerIrq => on_timer, line 18, context hardware, hart 0, Hardware;
    #[cfg(any())]
    absent: AbsentToken = AbsentIrq => missing_handler, line 19, context executor, hart 0, Hardware;
}
"#;
    let case = scratch.path().join("case.rs");
    let ir = scratch.path().join("exports.ll");
    let emit_ir = format!("--emit=llvm-ir={}", ir.display());
    fs::write(&case, source).unwrap();
    let run = |name: &str, args: &[&str]| {
        let export_args = ["--", emit_ir.as_str()];
        let output = Command::new("cargo")
            .args(args)
            .args(["--offline", "--locked", "--lib", "--manifest-path"])
            .arg(scratch.path().join("Cargo.toml"))
            .build_in(&scratch.path().join("build"))
            .env("CLIPPY_CONF_DIR", manifest.ancestors().nth(3).unwrap())
            .args(if args == ["rustc"] {
                &export_args[..]
            } else {
                &["--", "-D", "warnings"][..]
            })
            .output()
            .unwrap();
        fs::write(scratch.path().join(format!("{name}.log")), &output.stderr).unwrap();
        output
    };
    let pass = run("macro", &["clippy"]);
    assert!(
        pass.status.success(),
        "{}",
        String::from_utf8_lossy(&pass.stderr)
    );

    // A token, an entry's proof, its part and the witness of its vector's call
    // are the table's to make: the makers are unsafe to call.
    for (name, forged) in [
        (
            "direct",
            "TimerToken(oer_soc_espressif_family_interrupt_table::__private::Unique::new())",
        ),
        (
            "direct-proof",
            "{ static CELL: oer_soc_espressif_family_interrupt_table::HandlerCell<TimerIrq> = oer_soc_espressif_family_interrupt_table::HandlerCell::new(); extern \"C\" fn mine() {} oer_soc_espressif_family_interrupt_table::__private::EntryProof::<TimerToken>::new(mine, &CELL) }",
        ),
        (
            "direct-vector",
            "oer_soc_espressif_family_interrupt_table::__private::vector::<TimerToken>(|_part, _here| {})",
        ),
        (
            "direct-task-vector",
            "{ fn witness<E: oer_soc_espressif_family_interrupt_table::TaskEntry, H: oer_soc_espressif_family_interrupt_table::TaskHost<E>>() { oer_soc_espressif_family_interrupt_table::__private::task_vector::<E, H>() } }",
        ),
    ] {
        fs::write(
            &case,
            format!("{source}\npub fn forge() {{ let _ = {forged}; }}\n"),
        )
        .unwrap();
        let reject = run(name, &["rustc"]);
        let stderr = String::from_utf8_lossy(&reject.stderr);
        assert_eq!(reject.status.code(), Some(101), "{name}: {stderr}");
        assert!(stderr.contains("error[E0133]"), "{name}: {stderr}");
    }

    // A vector has no name, and its address in the table no operation.
    for (name, called, expected) in [
        ("vector-by-name", "TimerToken::__handler()", "error[E0599]"),
        (
            "vector-by-table",
            "INTERRUPT_TABLE[0].handler.unwrap()()",
            "error[E0618]",
        ),
        (
            "vector-by-proof",
            "<TimerToken as oer_soc_espressif_family_interrupt_table::Entry>::PROOF.vector()()",
            "error[E0618]",
        ),
    ] {
        fs::write(&case, format!("{source}\npub fn call() {{ {called}; }}\n")).unwrap();
        let reject = run(name, &["rustc"]);
        let stderr = String::from_utf8_lossy(&reject.stderr);
        assert_eq!(reject.status.code(), Some(101), "{name}: {stderr}");
        assert!(stderr.contains(expected), "{name}: {stderr}");
    }

    for (name, body, expected) in [
        (
            "wrong-signature",
            r#"oer_soc_espressif_family_interrupt_table::link_fn! { @function oer_soc_espressif_family_interrupt_table::__FakeClockSlot, "__oer_test_clock" => unsafe extern "C" fn bad() -> u8 { 0 } }"#,
            "mismatched types",
        ),
        (
            "wrong-kind",
            r#"unsafe extern "C" fn clock() -> u64 { 0 } oer_soc_espressif_family_interrupt_table::link_fn! { @static oer_soc_espressif_family_interrupt_table::__FakeClockSlot, "__oer_test_clock" => static BAD: unsafe extern "C" fn() -> u64 = clock; }"#,
            "a function slot cannot define a static",
        ),
        (
            "wrong-name",
            r#"oer_soc_espressif_family_interrupt_table::link_fn! { @function oer_soc_espressif_family_interrupt_table::__FakeClockSlot, "memcpy" => unsafe extern "C" fn bad() -> u64 { 0 } }"#,
            "definition names another slot",
        ),
        (
            "wrong-abi",
            r#"oer_soc_espressif_family_interrupt_table::link_fn! { @function oer_soc_espressif_family_interrupt_table::__FakeClockSlot, "__oer_test_clock" => unsafe extern "Rust" fn bad() -> u64 { 0 } }"#,
            "mismatched types",
        ),
        (
            "free-name",
            r#"oer_soc_espressif_family_interrupt_table::link_fn! { export "memcpy" => static BAD: u8 = 0; }"#,
            "no rules expected",
        ),
        (
            "missing-proof",
            r#"struct Forged;
impl oer_soc_espressif_family_interrupt_table::Entry for Forged {
    type Part = TimerIrq;
    const LINE: u8 = 18;
    const LEVEL: u8 = 2;
    const HART: u8 = 0;
    const CLASS: oer_soc_espressif_family_interrupt_table::Class = oer_soc_espressif_family_interrupt_table::Class::Hardware;
    fn storage() -> &'static oer_soc_espressif_family_interrupt_table::__private::StaticCell<TimerIrq> {
        <TimerToken as oer_soc_espressif_family_interrupt_table::Entry>::storage()
    }
}"#,
            "not all trait items implemented",
        ),
        (
            "foreign-proof",
            "const BAD: oer_soc_espressif_family_interrupt_table::__private::EntryProof<RadioToken> = <TimerToken as oer_soc_espressif_family_interrupt_table::Entry>::PROOF;",
            "mismatched types",
        ),
    ] {
        fs::write(&case, format!("{source}\n{body}\n")).unwrap();
        let reject = run(name, &["rustc"]);
        let stderr = String::from_utf8_lossy(&reject.stderr);
        assert_eq!(reject.status.code(), Some(101), "{name}: {stderr}");
        assert!(stderr.contains(expected), "{name}: {stderr}");
    }

    fs::write(&case, source).unwrap();
    let compiled = run("exports", &["rustc"]);
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let ir = fs::read_to_string(ir).unwrap();
    for symbol in [
        "@__OER_INTERRUPT_TABLE =",
        "@__oer_interrupt_h0_l17()",
        "@__oer_interrupt_h0_l18()",
    ] {
        assert!(ir.contains(symbol), "missing {symbol}");
    }
    assert!(!ir.contains("@__oer_interrupt_h0_l19"));
}
