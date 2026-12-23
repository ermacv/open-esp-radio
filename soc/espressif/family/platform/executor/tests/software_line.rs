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

// Inline const checks in a runtime constructor are evaluated when it is
// monomorphized. A metadata-only UI check cannot observe their rejection.
#[test]
fn a_software_interrupt_past_the_last_is_rejected_at_monomorphization() {
    use oer_tools_test_ui_cases::BuildIn;
    use std::{fs, path::Path, process::Command};

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch_root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(scratch_root).expect("create compiler scratch root");
    let scratch = tempfile::tempdir_in(scratch_root).expect("own compiler scratch");
    let source = fs::read_to_string(manifest.join("tests/ui/codegen/software_interrupt_range.rs"))
        .expect("read the paired case")
        .replace(
            "__SOFTWARE_LINE__",
            &manifest.join("src/software_line.rs").to_string_lossy(),
        );
    fs::write(
        scratch.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"software-line\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[lib]\npath = \"case.rs\"\n[dependencies]\noer-soc-espressif-family-contracts-platform = {{ path = {:?} }}\noer-portable-machine-riscv = {{ path = {:?} }}\n",
            manifest.join("../../contracts/platform"),
            manifest.join("../../../../../portable/machine/riscv")
        ),
    )
    .expect("write isolated compiler manifest");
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
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), accepted, "{mode}: {stderr}");
        if !accepted {
            assert!(stderr.contains("error[E0080]"), "{stderr}");
            assert!(
                stderr.contains("software interrupt is out of range"),
                "{stderr}"
            );
        }
    }
}
