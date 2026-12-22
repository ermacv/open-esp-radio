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

#[test]
fn contexts_and_directions_are_checked_at_compile_time() {
    oer_tools_test_ui_cases::run(env!("CARGO_MANIFEST_DIR"), env!("CARGO_TARGET_TMPDIR"), &[]);
}

// Static initializers exercise metadata-only checks above. Runtime calls
// must also reject these bindings when their inline const is monomorphized.
#[test]
fn signal_raisers_are_checked_during_codegen() {
    use oer_tools_test_ui_cases::BuildIn;
    use std::{fs, path::Path, process::Command};

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch_root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(scratch_root).expect("create compiler scratch root");
    let scratch = tempfile::tempdir_in(scratch_root).expect("own compiler scratch");
    fs::write(
        scratch.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"signal-codegen\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[lib]\npath = \"case.rs\"\n[dependencies]\noer-soc-espressif-family-platform-interrupt-table = {{ path = {manifest:?}, features = [\"test-support\"] }}\n"
        ),
    )
    .expect("write isolated compiler manifest");
    // A handler below its executor, and one above it, each built through a
    // runtime constructor.
    let (case, expected) = (
        "handler_direction",
        "a signal handler must be above its executor",
    );
    let source = format!(
        "use oer_soc_espressif_family_platform_interrupt_table::signal::{{FromHandler, IrqSignal, host::Deferred}};\n\
         include!(\"{}/tests/ui/support/table.rs\");\n\
         #[cfg(ui_reject)]\n\
         pub fn runtime() -> IrqSignal<Deferred> {{ IrqSignal::new::<FromHandler<WakeToken>, ExecutorToken>() }}\n\
         #[cfg(not(ui_reject))]\n\
         pub fn runtime() -> IrqSignal<Deferred> {{ IrqSignal::new::<FromHandler<IrqToken>, ExecutorToken>() }}\n",
        manifest.display()
    );
    for (mode, cfg, accepted) in [("pass", "any()", true), ("reject", "all()", false)] {
        fs::write(
            scratch.path().join("case.rs"),
            source.replace("ui_reject", cfg),
        )
        .expect("write paired case");
        let result = Command::new("cargo")
            .args(["build", "--offline", "--lib", "--manifest-path"])
            .arg(scratch.path().join("Cargo.toml"))
            .build_in(&scratch.path().join("build"))
            .output()
            .expect("run pinned compiler");
        fs::write(
            scratch.path().join(format!("{case}-{mode}.log")),
            &result.stderr,
        )
        .expect("save compiler diagnostics");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), accepted, "{case}/{mode}: {stderr}");
        if !accepted {
            assert!(stderr.contains("error[E0080]"), "{stderr}");
            assert!(stderr.contains(expected), "{stderr}");
        }
    }
}
