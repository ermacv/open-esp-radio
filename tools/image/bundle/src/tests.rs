use super::*;
use oer_tools_os_durable::Memory;

/// A chip with a flash map, whose bundles hold an OTA selection, from the
/// layer files this build compiled in.
fn profile() -> oer_tools_chip_profile::Profile {
    oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_tools_chip_profile::Profile::tracked(id).unwrap())
        .find(|profile| profile.facts.flash.is_some())
        .unwrap()
}

/// The directory every test's bundles live below, in its own `Memory`.
fn root() -> &'static Path {
    Path::new("/target/fw")
}

/// The build of a package without its default features.
fn measuring() -> Build {
    Build::Package(BuildChoice {
        features: vec!["oer/esp32s31".to_owned()],
        default_features: false,
        instrumentation: Vec::new(),
    })
}

/// A bundle staged in `fs` for `output` whose application holds
/// `application`.
fn staged(fs: &Memory, output: &Path, application: &[u8]) -> ImageBundle {
    let profile = profile();
    let staging = staging_directory(output).unwrap();
    remove_directory(fs, &staging).unwrap();
    oer_tools_os_durable::create_directories(fs, &staging, Durability::Cached).unwrap();
    let mut bundle = ImageBundle::new(
        &staging,
        &profile,
        profile.facts.flash.clone().unwrap(),
        measuring(),
    );
    bundle.otadata = true;
    for (file, bytes) in [
        (bundle.bootloader(), &b"boot"[..]),
        (bundle.partitions(), b"table"),
        (bundle.application(), application),
        (bundle.otadata().unwrap(), b"select"),
    ] {
        fs.put(&file, bytes).unwrap();
    }
    bundle
}

#[test]
fn a_snapshot_holds_the_published_bytes_in_write_order() {
    let fs = Memory::new();
    let output = root().join("bundle");
    let bundle = staged(&fs, &output, b"app").publish(&fs, &output).unwrap();
    let snapshot = ImageBundle::load(&fs, &output)
        .unwrap()
        .snapshot(&fs)
        .unwrap();
    assert_eq!(bundle.directory, output);
    assert_eq!(
        snapshot
            .segments
            .iter()
            .map(|segment| segment.description)
            .collect::<Vec<_>>(),
        [
            "bootloader",
            "partition table",
            "application",
            "OTA selection"
        ]
    );
    assert_eq!(snapshot.segments[2].data, b"app");
    assert_eq!(
        snapshot.segments[2].sha256,
        oer_tools_os_durable::sha256_bytes(b"app")
    );
}

#[test]
fn a_flash_file_changed_after_publication_is_refused() {
    let fs = Memory::new();
    let output = root().join("bundle");
    let bundle = staged(&fs, &output, b"app").publish(&fs, &output).unwrap();
    fs.put(&bundle.application(), b"other").unwrap();
    assert!(ImageBundle::load(&fs, &output).is_err());
    assert!(bundle.snapshot(&fs).is_err());
}

#[test]
fn a_publication_replaces_the_bundle_whole() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"first")
        .publish(&fs, &output)
        .unwrap();
    // A build that fails leaves its staging directory unpublished.
    drop(staged(&fs, &output, b"half"));
    let snapshot = ImageBundle::load(&fs, &output)
        .unwrap()
        .snapshot(&fs)
        .unwrap();
    assert_eq!(snapshot.segments[2].data, b"first");
    staged(&fs, &output, b"second")
        .publish(&fs, &output)
        .unwrap();
    let snapshot = ImageBundle::load(&fs, &output)
        .unwrap()
        .snapshot(&fs)
        .unwrap();
    assert_eq!(snapshot.segments[2].data, b"second");
    assert_eq!(fs.kind(&staging_directory(&output).unwrap()).unwrap(), None);
}

#[test]
fn only_its_own_staging_directory_publishes() {
    let fs = Memory::new();
    let bundle = staged(&fs, &root().join("bundle"), b"app");
    assert!(bundle.publish(&fs, &root().join("elsewhere")).is_err());
}

#[test]
fn a_snapshot_materializes_each_segment_as_a_file() {
    let fs = Memory::new();
    let output = root().join("bundle");
    let snapshot = staged(&fs, &output, b"app")
        .publish(&fs, &output)
        .unwrap()
        .snapshot(&fs)
        .unwrap();
    let private = Path::new("/private");
    fs.create_dir(private).unwrap();
    let files = snapshot.materialize(&fs, private).unwrap();
    assert_eq!(files.len(), 4);
    assert_eq!(fs.read(&files[2].1).unwrap(), b"app");
    assert_eq!(files[2].0, snapshot.segments[2].offset);
    // The directory is the caller's fresh one: a file already there is
    // refused, not overwritten.
    assert!(snapshot.materialize(&fs, private).is_err());
    assert_eq!(fs.read(&files[2].1).unwrap(), b"app");
}

#[test]
fn purpose_round_trips_and_the_shared_flash_reader_refuses_analysis() {
    let fs = Memory::new();
    for purpose in [Purpose::Flash, Purpose::Analysis] {
        let output = root().join(format!("{purpose:?}"));
        let mut bundle = staged(&fs, &output, b"app");
        bundle.purpose = purpose;
        let published = bundle.publish(&fs, &output).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs.read(&output.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest["schema"], 9);
        assert_eq!(manifest["purpose"], format!("{purpose:?}"));
        let loaded = ImageBundle::load(&fs, &output).unwrap();
        assert_eq!(loaded, published);
        match purpose {
            Purpose::Flash => assert_eq!(loaded.snapshot(&fs).unwrap().segments[2].data, b"app"),
            Purpose::Analysis => {
                let error = loaded.snapshot(&fs).unwrap_err().to_string();
                assert!(
                    error.contains("purpose Analysis") && error.contains("cannot be flashed"),
                    "{error}"
                );
                // Copies for archived HIL applications keep the restriction.
                let copy = loaded
                    .with_application(&fs, &loaded.application(), &root().join("copy"))
                    .unwrap();
                assert_eq!(
                    ImageBundle::load(&fs, &copy.directory).unwrap().purpose,
                    Purpose::Analysis
                );
                assert!(copy.snapshot(&fs).is_err());
            }
        }
        // Ordinary loading still checks file integrity for either purpose.
        fs.put(&loaded.application(), b"changed").unwrap();
        assert!(ImageBundle::load(&fs, &output).is_err());
    }
}

#[test]
fn schema_six_and_missing_purpose_cannot_default_to_flash() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"app").publish(&fs, &output).unwrap();
    let path = output.join(MANIFEST);
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().remove("purpose");
    manifest["schema"] = 6.into();
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(
        error.contains("has schema 6") && error.contains("reads schema 9"),
        "{error}"
    );
    manifest["schema"] = SCHEMA.into();
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(error.contains("missing field `purpose`"), "{error}");
}

#[test]
fn a_manifest_without_its_schema_is_refused_by_the_key_s_name() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"app").publish(&fs, &output).unwrap();
    let path = output.join(MANIFEST);
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().remove("schema");
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(
        error.contains("has no `schema`") && error.contains("reads schema 9"),
        "{error}"
    );
}

#[test]
fn a_bundle_says_what_it_was_built_from_and_one_that_does_not_is_refused() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"app").publish(&fs, &output).unwrap();
    assert_eq!(ImageBundle::load(&fs, &output).unwrap().build, measuring());

    let path = output.join(MANIFEST);
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    // A catalog project's bundle says so, with no choice of features.
    manifest["build"] = serde_json::json!("esp-idf");
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    assert_eq!(
        ImageBundle::load(&fs, &output).unwrap().build,
        Build::EspIdf
    );

    // A schema-9 bundle without its build is refused, not read as no
    // features: the field has no default.
    manifest.as_object_mut().unwrap().remove("build");
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(error.contains("missing field `build`"), "{error}");

    // So is a bundle of schema 8, written before bundles said it.
    manifest["schema"] = 8.into();
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(error.contains("has schema 8"), "{error}");
}
