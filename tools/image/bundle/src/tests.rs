use super::*;
use oer_tools_os_durable::{Memory, jsonl::Durability};

/// A tracked chip's profile, from the layer files this build compiled in.
fn profile() -> oer_tools_chip_profile::Profile {
    oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap()
}

/// The offsets a test's bundle places its files at, the OTA selection
/// among them.
fn flash() -> BTreeMap<Content, u32> {
    [
        (Content::Bootloader, 0x2000),
        (Content::PartitionTable, 0x8000),
        (Content::Application, 0x10000),
        (Content::OtaSelection, 0xd000),
    ]
    .into()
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

/// A bundle written in `fs` in `output`, emptied first as a build does,
/// whose application holds `application`; its manifest is not written yet.
fn staged(fs: &Memory, output: &Path, application: &[u8]) -> ImageBundle {
    let profile = profile();
    remove_directory(fs, output).unwrap();
    oer_tools_os_durable::create_directories(fs, output, Durability::Cached).unwrap();
    let bundle = ImageBundle::new(output, &profile, flash(), Start::Reset, measuring());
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
    let bundle = staged(&fs, &output, b"app").publish(&fs).unwrap();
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
    let bundle = staged(&fs, &output, b"app").publish(&fs).unwrap();
    fs.put(&bundle.application(), b"other").unwrap();
    assert!(ImageBundle::load(&fs, &output).is_err());
    assert!(bundle.snapshot(&fs).is_err());
}

#[test]
fn a_build_cut_short_leaves_no_loadable_bundle_and_the_next_build_writes_it_again() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"first").publish(&fs).unwrap();
    // A build that stops before its manifest leaves no bundle to load.
    drop(staged(&fs, &output, b"half"));
    assert!(ImageBundle::load(&fs, &output).is_err());
    staged(&fs, &output, b"second").publish(&fs).unwrap();
    // Written in place: nothing is renamed into it.
    assert!(fs.asked(oer_tools_os_durable::Operation::Rename).is_empty());
    let snapshot = ImageBundle::load(&fs, &output)
        .unwrap()
        .snapshot(&fs)
        .unwrap();
    assert_eq!(snapshot.segments[2].data, b"second");
}

#[test]
fn purpose_round_trips_and_the_shared_flash_reader_refuses_analysis() {
    let fs = Memory::new();
    for purpose in [Purpose::Flash, Purpose::Analysis] {
        let output = root().join(format!("{purpose:?}"));
        let mut bundle = staged(&fs, &output, b"app");
        bundle.purpose = purpose;
        let published = bundle.publish(&fs).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs.read(&output.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest["schema"], 13);
        // The manifest holds each file's offset and the start, not the
        // ROM's, the second stage's or the partition table's facts.
        assert_eq!(
            manifest["flash"],
            serde_json::json!({
                "bootloader": 0x2000,
                "partition-table": 0x8000,
                "application": 0x10000,
                "ota-selection": 0xd000,
            })
        );
        assert_eq!(manifest["start"], "reset");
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
    staged(&fs, &output, b"app").publish(&fs).unwrap();
    let path = output.join(MANIFEST);
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().remove("purpose");
    manifest["schema"] = 6.into();
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(
        error.contains("has schema 6") && error.contains("reads schema 13"),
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
    staged(&fs, &output, b"app").publish(&fs).unwrap();
    let path = output.join(MANIFEST);
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().remove("schema");
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(
        error.contains("has no `schema`") && error.contains("reads schema 13"),
        "{error}"
    );
}

#[test]
fn a_bundle_says_what_it_was_built_from_and_one_that_does_not_is_refused() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"app").publish(&fs).unwrap();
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

#[test]
fn the_files_are_written_in_content_order_whatever_their_offsets() {
    let fs = Memory::new();
    let output = root().join("bundle");
    let mut bundle = staged(&fs, &output, b"app");
    // The OTA selection below the application is still written last.
    bundle.flash.insert(Content::OtaSelection, 0x9000);
    let offsets: Vec<_> = bundle
        .segments()
        .iter()
        .map(|segment| (segment.description, segment.offset))
        .collect();
    assert_eq!(
        offsets,
        [
            ("bootloader", 0x2000),
            ("partition table", 0x8000),
            ("application", 0x10000),
            ("OTA selection", 0x9000),
        ]
    );
}

#[test]
fn a_manifest_that_places_no_application_is_refused() {
    let fs = Memory::new();
    let output = root().join("bundle");
    staged(&fs, &output, b"app").publish(&fs).unwrap();
    let path = output.join(MANIFEST);
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    manifest["flash"]
        .as_object_mut()
        .unwrap()
        .remove("application");
    fs.put(&path, &serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    let error = ImageBundle::load(&fs, &output).unwrap_err().to_string();
    assert!(error.contains("places no application"), "{error}");
}
