use super::*;

#[test]
fn only_the_missing_package_is_invalidated() {
    let directory = tempfile::tempdir().expect("temporary fixture");
    let release = directory.path();
    let fingerprints = release.join(".fingerprint");
    for name in [
        "fixture-0123456789abcdef",
        "fixture-1111111111111111",
        "fixture-other-0123456789abcdef",
        "external-0123456789abcdef",
    ] {
        fs::create_dir_all(fingerprints.join(name)).expect("fingerprint");
    }
    let collector = Collector {
        packages: [(
            "fixture".into(),
            Package {
                id: "fixture".into(),
                name: "fixture".into(),
                manifest_path: release.join("Cargo.toml"),
            },
        )]
        .into(),
        release: release.into(),
        intermediates: release.into(),
        driver_id: "current".into(),
        limit: 4096,
    };
    collector
        .invalidate(&[("fixture".into(), "0123456789abcdef".into())].into())
        .expect("invalidate one package");
    assert!(!fingerprints.join("fixture-0123456789abcdef").exists());
    assert!(fingerprints.join("fixture-other-0123456789abcdef").exists());
    assert!(fingerprints.join("external-0123456789abcdef").exists());
    assert!(fingerprints.join("fixture-1111111111111111").exists());
}

#[test]
fn bin_reports_follow_the_elf_when_cargo_uplifts_a_cached_feature_variant() {
    let directory = tempfile::tempdir().expect("temporary fixture");
    let root = directory.path();
    let manifest = root.join("Cargo.toml");
    fs::write(&manifest, "fixture").expect("manifest");
    let release = root.join("firmware");
    fs::create_dir_all(release.join("deps")).expect("artifact directory");
    let binary = release.join("fixture");
    let collector = Collector {
        packages: BTreeMap::new(),
        release: release.clone(),
        intermediates: release.clone(),
        driver_id: "current".into(),
        limit: 4096,
    };
    for (hash, bytes) in [
        ("aaaaaaaaaaaaaaaa", b"same-data"),
        ("bbbbbbbbbbbbbbbb", b"same-data"),
    ] {
        let hashed = release.join(format!("deps/fixture-{hash}"));
        fs::write(&hashed, bytes).expect("ELF stand-in");
        if binary.exists() {
            fs::remove_file(&binary).expect("remove prior uplift");
        }
        fs::hard_link(hashed, &binary).expect("Cargo uplift");
        let facts = serde_json::json!({"schema":2,"driver_id":"current","manifest":manifest,
            "metadata_hash":hash,"max_move_bytes":4096,"records":[],"binary_sha256":oer_tools_os_durable::sha256_file(&oer_tools_os_durable::Host, &binary).expect("digest")});
        fs::write(
            release.join(format!("deps/fixture-{hash}.large-values.json")),
            facts.to_string(),
        )
        .expect("variant facts");
    }
    let artifact: Artifact = serde_json::from_value(serde_json::json!({"reason":"compiler-artifact", "target":{"name":"fixture","kind":["bin"]},"executable":binary})).expect("artifact");
    for (hash, bytes) in [
        ("aaaaaaaaaaaaaaaa", b"same-data"),
        ("bbbbbbbbbbbbbbbb", b"same-data"),
    ] {
        fs::remove_file(&binary).expect("remove prior uplift");
        fs::hard_link(release.join(format!("deps/fixture-{hash}")), &binary).expect("Cargo uplift");
        assert_eq!(fs::read(&binary).expect("uplift bytes"), bytes);
        assert_eq!(
            collector
                .facts(&artifact, &manifest)
                .expect("matching facts")["metadata_hash"],
            hash
        );
    }
}

#[test]
fn a_plain_cargo_cache_is_repaired_and_then_produces_identical_reports() {
    let directory = tempfile::tempdir().expect("temporary fixture");
    let root = directory.path();
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let binary = crate::compiler::build_host_tool(
        oer_tools_os_process::Parent::test_owner(),
        &source_root,
        &root.join("driver"),
        BINARY,
        BINARY,
    )
    .expect("build the pinned compiler driver in the test's own directory");
    for (path, contents) in [
        (
            ".cargo/config.toml",
            "[build]\nbuild-dir=\"{workspace-root}/intermediates\"\n",
        ),
        (
            "Cargo.toml",
            "[workspace]\nmembers=['app','helper','macros']\nexclude=['external']\nresolver='3'\n[profile.firmware]\ninherits='release'\npanic='abort'\n",
        ),
        (
            "app/Cargo.toml",
            "[package]\nname='app'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nhelper={path='../helper'}\nexternal={path='../external'}\nmacros={path='../macros'}\n",
        ),
        (
            "app/src/lib.rs",
            "#![no_std]\n#[inline(never)] pub fn run(value: &[u8;8192]) { helper::small(); external::generic(value); }",
        ),
        (
            "helper/Cargo.toml",
            "[package]\nname='helper'\nversion='0.1.0'\nedition='2024'\n",
        ),
        (
            "helper/src/lib.rs",
            "#![no_std]\n#[inline(never)] pub fn small() { core::hint::black_box(7); }",
        ),
        ("helper/build.rs", "fn main() {}"),
        (
            "external/Cargo.toml",
            "[package]\nname='external'\nversion='0.1.0'\nedition='2024'\n",
        ),
        (
            "external/src/lib.rs",
            "#![no_std]\n#[inline(never)] pub fn generic<T:Copy>(value: &T) { let copied=*value; core::hint::black_box(&copied); }",
        ),
        (
            "macros/Cargo.toml",
            "[package]\nname='macros'\nversion='0.1.0'\nedition='2024'\n[lib]\nproc-macro=true\n",
        ),
        ("macros/src/lib.rs", "extern crate proc_macro;"),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture directory");
        fs::write(path, contents).expect("fixture source");
    }
    let cache = root.join("cache");
    let target = "riscv32imafc-unknown-none-elf";
    let mut command = crate::cargo::command(oer_tools_os_process::Parent::test_owner());
    command
        .current_dir(root)
        .args([
            "build",
            "--offline",
            "-p",
            "app",
            "--profile",
            "firmware",
            "--target",
            target,
        ])
        .env("CARGO_TARGET_DIR", &cache)
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER");
    let log = BuildLog::create(
        oer_tools_os_process::Parent::test_owner(),
        &root.join("build.log"),
    )
    .expect("fixture log");
    log.run(&mut command, "plain compiler cache")
        .expect("ordinary rustc build");
    let manifests: Vec<_> = workspace(oer_tools_os_process::Parent::test_owner(), root, &cache)
        .expect("metadata")
        .packages
        .into_iter()
        .map(|package| package.manifest_path)
        .collect();
    command
        .env("RUSTC_WRAPPER", &binary)
        .env("OER_LARGE_VALUES_TARGET", target)
        .env("OER_LARGE_VALUES_LIMIT", "4096")
        .env(
            "OER_LARGE_VALUES_WORKSPACE",
            serde_json::to_string(&manifests).expect("workspace JSON"),
        )
        .env(
            "OER_LARGE_VALUES_DRIVER_ID",
            oer_tools_os_durable::sha256_file(&oer_tools_os_durable::Host, &binary)
                .expect("driver digest"),
        );
    let mut first = build(
        oer_tools_os_process::Parent::test_owner(),
        &mut command,
        &log,
        &CargoBuild {
            root,
            cache: &cache,
            target,
            profile: "firmware",
        },
        "runtime",
        root,
    )
    .expect("recover missing reports");
    let checked: Vec<_> = first
        .crates
        .iter()
        .filter(|coverage| coverage.status == "checked")
        .collect();
    assert_eq!(checked.len(), 2);
    assert!(
        first
            .crates
            .iter()
            .any(|coverage| coverage.status == "outside workspace (ordinary rustc)")
    );
    assert!(
        first
            .crates
            .iter()
            .any(|coverage| coverage.status == "host (ordinary rustc)")
    );
    assert!(checked.iter().any(|coverage| {
        coverage.facts.as_ref().expect("checked facts")["records"]
            .as_array()
            .expect("records")
            .iter()
            .any(|record| record["instance"] == "external::generic::<[u8; 8192]>")
    }));
    let mut second = build(
        oer_tools_os_process::Parent::test_owner(),
        &mut command,
        &log,
        &CargoBuild {
            root,
            cache: &cache,
            target,
            profile: "firmware",
        },
        "runtime",
        root,
    )
    .expect("Fresh reports");
    assert_eq!(
        serde_json::to_value(&first).expect("first JSON"),
        serde_json::to_value(&second).expect("second JSON")
    );
    first.publish(root).expect("image reports");
    let second_output = root.join("second-report");
    fs::create_dir(&second_output).expect("second output");
    second.publish(&second_output).expect("Fresh image reports");
    for name in ["large-values.json", "large-values.txt"] {
        assert_eq!(
            fs::read(root.join(name)).expect("first report"),
            fs::read(second_output.join(name)).expect("Fresh report")
        );
    }
    fn report_files(directory: &Path) -> usize {
        fs::read_dir(directory)
            .expect("cache entries")
            .map(|entry| {
                let path = entry.expect("cache entry").path();
                if path.is_dir() {
                    report_files(&path)
                } else {
                    usize::from(path.to_string_lossy().ends_with(SUFFIX))
                }
            })
            .sum()
    }
    // The explicit metadata filter excludes the external dependency even
    // though its source is below the same root, and excludes host units.
    let metadata = workspace(oer_tools_os_process::Parent::test_owner(), root, &cache)
        .expect("configured metadata");
    assert_eq!(metadata.build_directory, root.join("intermediates"));
    assert_eq!(report_files(&cache), 0);
    assert_eq!(report_files(&metadata.build_directory), 2);
    let messages = fs::read(root.join("runtime-compiler-artifacts.jsonl")).expect("Cargo messages");
    for line in messages
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let value: Value = serde_json::from_slice(line).expect("Cargo JSON");
        if value["reason"] == "compiler-artifact" {
            assert_eq!(value["fresh"], true);
        }
    }
    // A later ordinary build can reuse the same metadata hash after the
    // source changes. Existing sidecars must not certify the newer unit.
    fs::write(
        root.join("app/src/lib.rs"),
        "#![no_std]\n#[inline(never)] pub fn run() { helper::small(); }",
    )
    .expect("changed source");
    let mut plain = crate::cargo::command(oer_tools_os_process::Parent::test_owner());
    plain
        .current_dir(root)
        .args([
            "build",
            "--offline",
            "-p",
            "app",
            "--profile",
            "firmware",
            "--target",
            target,
        ])
        .env("CARGO_TARGET_DIR", &cache)
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER");
    log.run(&mut plain, "ordinary rebuild after source change")
        .expect("ordinary rebuild");
    let repaired = build(
        oer_tools_os_process::Parent::test_owner(),
        &mut command,
        &log,
        &CargoBuild {
            root,
            cache: &cache,
            target,
            profile: "firmware",
        },
        "runtime",
        root,
    )
    .expect("repair older facts");
    assert!(
        repaired
            .crates
            .iter()
            .filter_map(|coverage| coverage.facts.as_ref())
            .all(|facts| facts["records"].as_array().expect("records").is_empty())
    );
}

#[test]
fn a_primary_rlib_and_staticlib_uplift_needs_no_separate_rmeta() {
    let directory = tempfile::tempdir().expect("temporary fixture");
    let release = directory.path();
    let deps = release.join("deps");
    fs::create_dir(&deps).expect("deps");
    let manifest = release.join("Cargo.toml");
    fs::write(&manifest, "fixture").expect("manifest");
    for extension in ["rlib", "a"] {
        let hashed = deps.join(format!("libfixture-0123456789abcdef.{extension}"));
        fs::write(&hashed, b"library").expect("library");
        fs::hard_link(hashed, release.join(format!("libfixture.{extension}"))).expect("uplift");
    }
    let facts = serde_json::json!({"schema":2,"driver_id":"current","manifest":manifest,
        "metadata_hash":"0123456789abcdef","max_move_bytes":4096,"records":[]});
    fs::write(
        deps.join("fixture-0123456789abcdef.large-values.json"),
        facts.to_string(),
    )
    .expect("facts");
    let artifact:Artifact = serde_json::from_value(serde_json::json!({"reason":"compiler-artifact",
        "target":{"name":"fixture","kind":["rlib","staticlib"]},"filenames":[release.join("libfixture.rlib"),release.join("libfixture.a")]})).expect("artifact");
    let collector = Collector {
        packages: BTreeMap::new(),
        release: release.into(),
        intermediates: release.into(),
        driver_id: "current".into(),
        limit: 4096,
    };
    assert_eq!(
        collector
            .facts(&artifact, &manifest)
            .expect("uplifted facts"),
        facts
    );
}

#[test]
fn copied_uplifts_in_a_separate_build_directory_require_unique_matching_outputs() {
    let directory = tempfile::tempdir().expect("temporary fixture");
    let root = directory.path();
    let manifest = root.join("Cargo.toml");
    fs::write(&manifest, "fixture").expect("manifest");
    let release = root.join("outputs/firmware");
    let intermediates = root.join("intermediates/firmware");
    let deps = intermediates.join("deps");
    fs::create_dir_all(&deps).expect("compiler outputs");
    fs::create_dir_all(&release).expect("uplift outputs");
    let collector = Collector {
        packages: [(
            "fixture".into(),
            Package {
                id: "fixture".into(),
                name: "fixture".into(),
                manifest_path: manifest.clone(),
            },
        )]
        .into(),
        release: release.clone(),
        intermediates: intermediates.clone(),
        driver_id: "current".into(),
        limit: 4096,
    };
    for (name, kind, binary) in [
        ("fixture", "bin", true),
        ("libfixture.rlib", "rlib", false),
        ("libfixture.a", "staticlib", false),
    ] {
        let hashed_name = if binary {
            "fixture-0123456789abcdef".into()
        } else {
            format!(
                "libfixture-0123456789abcdef.{}",
                kind.replace("staticlib", "a")
            )
        };
        let hashed = deps.join(hashed_name);
        fs::write(&hashed, b"selected unit").expect("compiler output");
        let sidecar = deps.join("fixture-0123456789abcdef.large-values.json");
        let facts = serde_json::json!({"schema":2,"driver_id":"current","manifest":manifest,
            "metadata_hash":"0123456789abcdef","max_move_bytes":4096,"records":[],
            "binary_sha256":oer_tools_os_durable::sha256_file(&oer_tools_os_durable::Host, &hashed).expect("digest")});
        fs::write(&sidecar, facts.to_string()).expect("compiler facts");
        let uplift = release.join(name);
        fs::copy(&hashed, &uplift).expect("Cargo copy across filesystems");
        fs::File::options()
            .write(true)
            .open(&uplift)
            .expect("uplift")
            .set_modified(
                fs::metadata(&sidecar)
                    .expect("facts")
                    .modified()
                    .expect("mtime")
                    + std::time::Duration::from_secs(1),
            )
            .expect("copy postdates the facts");
        let message = serde_json::json!({"reason":"compiler-artifact", "package_id":"fixture",
            "manifest_path":manifest,"target":{"name":"fixture","kind":[kind]},
            "filenames":[uplift],"executable":binary.then_some(&uplift)});
        let artifact: Artifact = serde_json::from_value(message.clone()).expect("Cargo artifact");
        assert_eq!(collector.artifact(&artifact).expect("copied unit"), hashed);
        let (report, missing) = collector
            .collect(message.to_string().as_bytes(), "runtime")
            .expect("collect copied output");
        assert!(missing.is_empty());
        assert_eq!(report.crates[0].status, "checked");
        assert_eq!(report.crates[0].facts.as_ref(), Some(&facts));

        let written = fs::metadata(&sidecar)
            .expect("facts")
            .modified()
            .expect("mtime");
        let compiler_output = fs::File::options()
            .write(true)
            .open(&hashed)
            .expect("compiler output");
        compiler_output
            .set_modified(written + std::time::Duration::from_secs(1))
            .expect("ordinary rebuild postdates facts");
        assert!(
            collector
                .facts(&artifact, &manifest)
                .unwrap_err()
                .to_string()
                .contains("compiler facts predate the artifact")
        );
        compiler_output
            .set_modified(written)
            .expect("restore current facts");

        fs::remove_file(&sidecar).expect("missing facts");
        let (_, missing) = collector
            .collect(message.to_string().as_bytes(), "runtime")
            .expect("record the exact missing unit");
        assert_eq!(
            missing,
            [("fixture".into(), "0123456789abcdef".into())].into()
        );
        let fingerprint = intermediates.join(".fingerprint/fixture-0123456789abcdef");
        fs::create_dir_all(&fingerprint).expect("unit fingerprint");
        collector
            .invalidate(&missing)
            .expect("invalidate in build-dir");
        assert!(!fingerprint.exists());

        let duplicate = deps.join(
            hashed
                .file_name()
                .expect("name")
                .to_str()
                .expect("UTF-8")
                .replace("0123456789abcdef", "1111111111111111"),
        );
        fs::copy(&hashed, &duplicate).expect("byte-identical feature variant");
        assert!(
            collector
                .artifact(&artifact)
                .unwrap_err()
                .to_string()
                .contains("ambiguous copied Cargo artifact")
        );
        fs::remove_file(duplicate).expect("remove other variant");
    }
}
