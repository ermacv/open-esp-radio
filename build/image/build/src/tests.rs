use super::*;
use oer_os_files::{FileSystem, Kind, Memory, Operation};

#[test]
fn the_repository_directory_is_this_package() {
    assert!(env!("CARGO_MANIFEST_DIR").ends_with("build/image/build"));
}

#[test]
fn an_application_selects_its_features_alone() {
    let mut application = Application {
        package: "station".into(),
        binary: "station".into(),
        features: vec!["a".into(), "b".into()],
        default_features: false,
    };
    assert_eq!(
        application.feature_arguments(),
        ["--no-default-features", "--features", "a,b"]
    );
    application.features.clear();
    application.default_features = true;
    assert!(application.feature_arguments().is_empty());
}

#[test]
fn every_chip_with_images_places_its_files_in_write_order() {
    let fs = memory_repository();
    let root = Path::new(ROOT);
    for profile in flash_profiles() {
        let facts = &profile.facts;
        let stage = crate::boot::second_stage(&fs, root, &facts.id).unwrap();
        let table =
            crate::boot::partitions(&fs, root, &facts.id, crate::boot::flash_mib(facts).unwrap())
                .unwrap();
        let placement = crate::boot::placement(crate::boot::rom(facts).unwrap(), &stage, &table);
        let offsets = placement.values().copied().collect::<Vec<_>>();
        assert!(offsets.is_sorted() && offsets.len() == 3, "{}", facts.id);
    }
}

#[test]
fn an_unchanged_embedded_runtime_keeps_its_timestamp() {
    let fs = Memory::new();
    let source = Path::new("/cache/runtime.bin");
    let target = Path::new("/cache/bootstrap/stage-two-runtime.bin");
    fs.put(source, b"runtime").unwrap();
    fs.create_dir(Path::new("/cache/bootstrap")).unwrap();
    replace_if_changed(&fs, source, target).unwrap();
    assert_eq!(fs.read(target).unwrap(), b"runtime");
    assert_eq!(fs.asked(Operation::Create).len(), 1);
    // The owner's alone.
    assert_eq!(fs.metadata(target).unwrap().mode & 0o7777, 0o600);
    // The same bytes again: nothing is written, so the timestamp Cargo
    // compares stays.
    replace_if_changed(&fs, source, target).unwrap();
    assert_eq!(fs.asked(Operation::Create).len(), 1);
    fs.put(source, b"changed").unwrap();
    replace_if_changed(&fs, source, target).unwrap();
    assert_eq!(fs.read(target).unwrap(), b"changed");
    assert_eq!(fs.asked(Operation::Create).len(), 2);
    // A copy cut short differs from its source: the next build writes it
    // again.
    fs.put(target, b"chan").unwrap();
    replace_if_changed(&fs, source, target).unwrap();
    assert_eq!(fs.read(target).unwrap(), b"changed");
    // A source that cannot be read replaces nothing.
    assert!(replace_if_changed(&fs, Path::new("/cache/missing.bin"), target).is_err());
    assert_eq!(fs.read(target).unwrap(), b"changed");
}

#[test]
fn a_file_written_again_is_the_one_there_emptied_and_a_new_one_is_created() {
    let fs = Memory::new();
    let path = Path::new("/sizes/summary.json");
    fs.put(path, b"the last summary, longer").unwrap();
    fs.set_mode(path, 0o600).unwrap();
    write_over(&fs, path, b"this one").unwrap();
    assert_eq!(fs.read(path).unwrap(), b"this one");
    // Written in place: nothing is removed, and the file keeps its mode.
    assert!(fs.asked(Operation::RemoveFile).is_empty());
    assert_eq!(fs.metadata(path).unwrap().mode & 0o7777, 0o600);
    let new = Path::new("/sizes/new.json");
    write_over(&fs, new, b"first").unwrap();
    assert_eq!(fs.read(new).unwrap(), b"first");
    // A directory under the name is refused and kept.
    fs.put(Path::new("/sizes/held/inner"), b"").unwrap();
    assert!(write_over(&fs, Path::new("/sizes/held"), b"x").is_err());
    assert_eq!(fs.read(Path::new("/sizes/held/inner")).unwrap(), b"");
}

/// Enforced checks of the runtime's stack and its interrupt stacks, and
/// with `placement` its placement too.
fn requested(placement: bool) -> Gates {
    Gates {
        enforced: Enforced::All,
        frames: false,
        stack: true,
        placement,
        interrupts: Some(oer_build_image_checks::interrupts::Required::Product),
        panics: false,
        copies: false,
        futures: false,
        polls: false,
        audit: None,
    }
}

/// A file system holding the empty directory `/bundle` of [`empty_bundle`],
/// as a build's [`crate::exclusion::Building`] leaves it.
fn bundle_fs() -> Memory {
    let fs = Memory::new();
    fs.create_dir(Path::new("/bundle")).unwrap();
    fs
}

/// An empty bundle in `/bundle` of the first tracked chip with a flash map.
fn empty_bundle() -> oer_build_image_bundle::ImageBundle {
    let profile = flash_profiles().remove(0);
    oer_build_image_bundle::ImageBundle::new(
        Path::new("/bundle"),
        &profile,
        flash(),
        oer_build_image_bundle::Start::Reset,
        package_build(),
    )
}

/// A test build's record: no memory, an analysis without a gate yet.
fn empty_record() -> crate::sizes::Building {
    let mut record = crate::sizes::record_of(oer_build_image_report::Provenance {
        commit: "commit".into(),
        dirty: false,
        rustc: "rustc".into(),
        chip: "esp32s31".into(),
        package: "image".into(),
        binary: "image".into(),
        target: "rv32".into(),
        profile: "firmware".into(),
        profile_settings: String::new(),
        features: Vec::new(),
        default_features: true,
        instrumentation: Vec::new(),
        purpose: oer_build_image_bundle::Purpose::Analysis,
        layout_seed: None,
        configuration_sha256: Default::default(),
        stack_policy: "stack.toml".into(),
        stack_policy_sources: Default::default(),
        flags: Default::default(),
    });
    record
        .memory
        .elfs
        .insert("runtime".into(), Default::default());
    record
}

/// The gates a published record holds.
fn written_gates(record: &oer_build_image_report::Report) -> &[oer_build_image_report::Gate] {
    match &record.analysis {
        oer_build_image_report::Analysis::Analyzed(analyzed) => &analyzed.gates,
        oer_build_image_report::Analysis::NotAnalyzed { reason } => {
            panic!("the record was not analysed: {reason}")
        }
    }
}

/// Where a test's bundle places its files: a fixture, as no test here
/// reads the offsets.
pub(crate) fn flash() -> std::collections::BTreeMap<oer_build_image_bundle::Content, u32> {
    use oer_build_image_bundle::Content;
    std::collections::BTreeMap::from([
        (Content::Bootloader, 0x2000),
        (Content::PartitionTable, 0x8000),
        (Content::Application, 0x10000),
    ])
}

/// The build of a test's bundle: a package with its defaults.
pub(crate) fn package_build() -> oer_build_image_bundle::Build {
    oer_build_image_bundle::Build::Package(oer_build_image_bundle::BuildChoice {
        features: Vec::new(),
        default_features: true,
        instrumentation: Vec::new(),
    })
}

fn outcome(results: &[(&str, CheckResult)]) -> CheckOutcome {
    CheckOutcome {
        results: results
            .iter()
            .map(|(name, result)| ((*name).to_owned(), result.clone()))
            .collect(),
        ..CheckOutcome::default()
    }
}

#[test]
fn passed_and_not_applicable_checks_are_recorded_and_pass() {
    let fs = bundle_fs();
    let mut bundle = empty_bundle();
    let mut record = empty_record();
    let checks = requested(false);
    let results = [
        ("stack", CheckResult::Passed),
        (
            "interrupts",
            CheckResult::NotApplicable("the image has no static interrupt table".into()),
        ),
    ];
    apply_outcome(
        &fs,
        &checks,
        CheckedElf::Runtime,
        outcome(&results),
        &mut bundle,
        &mut record,
    )
    .unwrap();
    assert_eq!(record.analyzed.gates.len(), 2);
    assert_eq!(record.analyzed.gates[1].check, "interrupts");
    // The reason a property does not apply is kept, in the record and as
    // a warning.
    assert_eq!(record.analyzed.gates[1].verdict.result(), results[1].1);
    assert!(
        record
            .analyzed
            .warnings()
            .iter()
            .any(|warning| warning.contains("no static interrupt table")),
        "{:?}",
        record.analyzed.warnings()
    );
    assert_eq!(
        fs.kind(&bundle.path(oer_build_image_report::FILE)).unwrap(),
        None
    );
}

#[test]
fn a_requested_check_with_missing_data_or_no_result_fails_the_build() {
    let fs = bundle_fs();
    let mut bundle = empty_bundle();
    let mut record = empty_record();
    let checks = requested(true);
    let results = [
        ("stack", CheckResult::Passed),
        (
            "placement",
            CheckResult::MissingContract("the chip data has no [placement]".into()),
        ),
    ];
    let error = apply_outcome(
        &fs,
        &checks,
        CheckedElf::Runtime,
        outcome(&results),
        &mut bundle,
        &mut record,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("placement") && error.contains("missing contract"),
        "{error}"
    );
    assert!(
        error.contains("interrupts") && error.contains("no result"),
        "{error}"
    );
    assert!(!error.contains("stack"), "{error}");
    // Every requested result is recorded, machine-readable, beside the
    // failed build.
    let written: oer_build_image_report::Report =
        serde_json::from_slice(&fs.read(&bundle.path(oer_build_image_report::FILE)).unwrap())
            .unwrap();
    assert_eq!(written_gates(&written), record.analyzed.gates);
    assert_eq!(written_gates(&written).len(), 3);
    let interrupts = written_gates(&written)
        .iter()
        .find(|gate| gate.check == "interrupts");
    assert!(matches!(
        interrupts.map(|gate| gate.verdict.result()),
        Some(CheckResult::Failed(_))
    ));
}

#[test]
fn a_reported_check_that_does_not_pass_is_a_warning() {
    let fs = bundle_fs();
    let mut bundle = empty_bundle();
    let mut record = empty_record();
    let checks = Gates {
        enforced: Enforced::Reported,
        ..requested(false)
    };
    let results = [("stack", CheckResult::Failed("no bound".into()))];
    apply_outcome(
        &fs,
        &checks,
        CheckedElf::Runtime,
        outcome(&results),
        &mut bundle,
        &mut record,
    )
    .unwrap();
    assert_eq!(record.analyzed.gates.len(), 2);
    assert!(
        record
            .analyzed
            .warnings()
            .iter()
            .any(|warning| warning.contains("stack") && warning.contains("no bound")),
        "{:?}",
        record.analyzed.warnings()
    );
    assert!(
        record
            .analyzed
            .warnings()
            .iter()
            .any(|warning| warning.contains("interrupts") && warning.contains("no result")),
        "{:?}",
        record.analyzed.warnings()
    );
    assert_eq!(
        fs.kind(&bundle.path(oer_build_image_report::FILE)).unwrap(),
        None
    );
}

/// The records name the seed that was asked for, so one that is lost on its way to the link
/// would be recorded all the same.
#[test]
fn the_seed_that_is_asked_for_is_the_one_the_link_gets() {
    let link = |seed| {
        let mut command = oer_os_process::Program::new("cargo");
        // As the image's Cargo command starts: the caller's own is removed.
        command.env_remove(LAYOUT_SEED_ENV);
        hand_seed(&mut command, seed);
        oer_build_chip_render::link::seed_arguments(&|name| {
            read_by_script(&command, name, |_| Some("9".to_owned()))
        })
        .unwrap()
    };
    assert_eq!(link(None), Vec::<String>::new());
    assert_eq!(
        link(NonZeroU32::new(7)),
        [
            "--shuffle-sections=.text.*=7",
            "--shuffle-sections=.rodata.*=7"
        ]
    );
}

#[test]
fn runtime_checks_refuse_requested_link_time_gates() {
    // The refusal comes before anything is read: the paths name nothing.
    let spec = ImageSpec {
        purpose: oer_build_image_bundle::Purpose::Flash,
        root: "/no-such-checkout".into(),
        chip: "esp32s31".into(),
        application: Application {
            package: "station".into(),
            binary: "station".into(),
            features: Vec::new(),
            default_features: true,
        },
        stack_policy: "no-such-stack.toml".into(),
        layout_seed: None,
        runtime_environment: Vec::new(),
        output: "/no-such-checkout/target/fw/station".into(),
        checks: Some(requested(false)),
        level: crate::Level::Size,
    };
    for check in [RuntimeCheck::Types, RuntimeCheck::Clippy] {
        let error = super::check(oer_os_process::Parent::test_owner(), &spec, check)
            .unwrap_err()
            .to_string();
        assert!(error.contains("runtime check"), "{error}");
    }
}

/// The repository's root in a test's file system.
pub(crate) const ROOT: &str = "/repository";

/// Every tracked chip profile whose ROM loads images from its module's
/// flash.
pub(crate) fn flash_profiles() -> Vec<oer_build_chip_profile::Profile> {
    let profiles = oer_build_chip_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_build_chip_profile::Profile::tracked(id).unwrap())
        .filter(|profile| profile.facts.rom.is_some() && profile.facts.module.is_some())
        .collect::<Vec<_>>();
    assert!(!profiles.is_empty());
    profiles
}

/// The files of a repository whose tree a test reads whole, by their
/// paths below its root: every tracked chip file, the vendor SDK's boot
/// chain files, the peer chip's facts and the catalog's manifests.
fn repository_files() -> impl Iterator<Item = (&'static str, &'static str)> {
    oer_build_chip_facts::tracked::FILES
        .iter()
        .chain(oer_build_chip_boot_chain::tracked::FILES)
        .copied()
        .chain([
            (
                "soc/espressif/esp32c5/facts/peer.toml",
                include_str!("../../../../soc/espressif/esp32c5/facts/peer.toml"),
            ),
            (
                "soc/espressif/esp32c5/vendor/esp-idf/second-stage.toml",
                include_str!("../../../../soc/espressif/esp32c5/vendor/esp-idf/second-stage.toml"),
            ),
            (
                "soc/espressif/esp32c5/vendor/esp-idf/partitions/applications.csv",
                include_str!(
                    "../../../../soc/espressif/esp32c5/vendor/esp-idf/partitions/applications.csv"
                ),
            ),
            (
                "lab/peers/esp32c5-wifi-injector/firmware.toml",
                include_str!("../../../../lab/peers/esp32c5-wifi-injector/firmware.toml"),
            ),
            (
                "tools/vendor/references/esp32c5/ble-scan-request-counter/firmware.toml",
                include_str!(
                    "../../../../tools/vendor/references/esp32c5/ble-scan-request-counter/firmware.toml"
                ),
            ),
            (
                "tools/vendor/references/esp32s31/ble-scan-reference/firmware.toml",
                include_str!(
                    "../../../../tools/vendor/references/esp32s31/ble-scan-reference/firmware.toml"
                ),
            ),
            (
                "tools/vendor/references/esp32s31/ieee802154-reference/firmware.toml",
                include_str!(
                    "../../../../tools/vendor/references/esp32s31/ieee802154-reference/firmware.toml"
                ),
            ),
            (
                "tools/vendor/references/esp32s31/phy-tracking-reference/firmware.toml",
                include_str!(
                    "../../../../tools/vendor/references/esp32s31/phy-tracking-reference/firmware.toml"
                ),
            ),
        ])
}

/// The repository of [`repository_files`] at [`ROOT`].
pub(crate) fn memory_repository() -> Memory {
    let fs = Memory::new();
    for (path, text) in repository_files() {
        fs.put(&Path::new(ROOT).join(path), text.as_bytes())
            .unwrap();
    }
    fs
}

#[test]
fn only_interrupts_rejects_failed_missing_and_absent_results() {
    for result in [
        Some(CheckResult::Failed("no bound".into())),
        Some(CheckResult::MissingContract("no interrupt table".into())),
        None,
    ] {
        let fs = bundle_fs();
        let mut bundle = empty_bundle();
        let mut record = empty_record();
        let checks = Gates {
            enforced: Enforced::Only([Check::Interrupts].into()),
            ..requested(false)
        };
        let mut results = vec![("stack", CheckResult::Failed("task has no bound".into()))];
        if let Some(result) = result {
            results.push(("interrupts", result));
        }
        let error = apply_outcome(
            &fs,
            &checks,
            CheckedElf::Runtime,
            outcome(&results),
            &mut bundle,
            &mut record,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.starts_with("requested checks did not pass: interrupts (Runtime):"),
            "{error}"
        );
        assert!(!error.contains("task has no bound"), "{error}");
        assert!(
            record
                .analyzed
                .warnings()
                .iter()
                .any(|warning| warning.contains("stack")
                    && warning.contains("reported only")
                    && warning.contains("task has no bound"))
        );
        let written: oer_build_image_report::Report =
            serde_json::from_slice(&fs.read(&bundle.path(oer_build_image_report::FILE)).unwrap())
                .unwrap();
        assert_eq!(written_gates(&written), record.analyzed.gates);
        assert_eq!(written_gates(&written).len(), 2);
    }
}

#[test]
fn enforced_frame_configuration_errors_and_missing_results_still_reject_both_elfs() {
    for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
        for frame_result in [
            Some(CheckResult::Failed("invalid frame exception".into())),
            None,
        ] {
            let fs = bundle_fs();
            let mut bundle = empty_bundle();
            let mut record = empty_record();
            let checks = Gates {
                enforced: Enforced::Only([Check::Frames, Check::Interrupts].into()),
                ..Gates::all(oer_build_image_checks::interrupts::Required::Product)
            };
            let mut results = vec![
                ("stack", CheckResult::Passed),
                ("interrupts", CheckResult::Passed),
                ("placement", CheckResult::Passed),
            ];
            if let Some(result) = frame_result {
                results.push(("frames", result));
            }
            let error = apply_outcome(
                &fs,
                &checks,
                elf,
                outcome(&results),
                &mut bundle,
                &mut record,
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains(&format!("frames ({elf:?})")), "{error}");
            assert_eq!(
                fs.kind(&bundle.path(oer_build_image_report::FILE)).unwrap(),
                Some(Kind::File)
            );
        }
    }
}

#[test]
fn frame_and_panic_warnings_pass_and_stack_failures_follow_the_gates() {
    for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
        for enforced in [Enforced::All, Enforced::Only([Check::Interrupts].into())] {
            let fs = bundle_fs();
            let checks = Gates {
                enforced,
                ..Gates::all(oer_build_image_checks::interrupts::Required::Product)
            };
            let results = [
                ("frames", CheckResult::Passed),
                ("panics", CheckResult::Passed),
                ("copies", CheckResult::Passed),
                ("futures", CheckResult::Passed),
                ("polls", CheckResult::Passed),
                ("stack", CheckResult::Passed),
                ("interrupts", CheckResult::Passed),
                ("placement", CheckResult::Passed),
            ];
            let warnings = [
                "frame `large` is 4097 bytes, above the 4096-byte move limit",
                "runtime reaches 1 panic sites in the hal layer, over its budget of 0",
            ];
            let mut reported = outcome(&results);
            reported.warnings = warnings.map(str::to_owned).into();
            let mut bundle = empty_bundle();
            let mut record = empty_record();
            apply_outcome(&fs, &checks, elf, reported, &mut bundle, &mut record).unwrap();
            assert_eq!(record.analyzed.warnings(), warnings);
            assert!(
                record
                    .analyzed
                    .gates
                    .iter()
                    .all(|gate| gate.verdict.result().passes())
            );

            let mut rejected = outcome(&results);
            rejected
                .results
                .iter_mut()
                .find(|(name, _)| name == "stack")
                .unwrap()
                .1 = CheckResult::Failed("proven stack exceeds its allocation".into());
            // A failed stack check fails where the gates enforce it, and is
            // reported otherwise: the link refuses a task stack neither
            // proven nor declared.
            let result = apply_outcome(&fs, &checks, elf, rejected, &mut bundle, &mut record);
            if checks.enforced.requires(oer_build_image_checks::STACK) {
                let error = result.unwrap_err().to_string();
                assert!(
                    error.contains("proven stack exceeds its allocation"),
                    "{error}"
                );
            } else {
                result.unwrap();
                assert!(
                    record
                        .analyzed
                        .warnings()
                        .iter()
                        .any(|warning| warning.contains("proven stack exceeds its allocation")),
                    "{:?}",
                    record.analyzed.warnings()
                );
            }
        }
    }
}

#[test]
fn only_interrupts_reports_failed_runtime_and_bootstrap_stacks() {
    for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
        let fs = bundle_fs();
        let mut bundle = empty_bundle();
        let mut record = empty_record();
        let checks = Gates {
            enforced: Enforced::Only([Check::Interrupts].into()),
            ..requested(true)
        };
        let results = [
            ("stack", CheckResult::Failed("no bound".into())),
            ("interrupts", CheckResult::Passed),
            ("placement", CheckResult::Failed("outside SRAM".into())),
        ];
        apply_outcome(
            &fs,
            &checks,
            elf,
            outcome(&results),
            &mut bundle,
            &mut record,
        )
        .unwrap();
        assert!(
            record
                .analyzed
                .warnings()
                .iter()
                .any(|warning| warning.contains("stack")
                    && warning.contains("reported only")
                    && warning.contains("no bound"))
        );
        if elf == CheckedElf::Runtime {
            assert!(
                record
                    .analyzed
                    .warnings()
                    .iter()
                    .any(|warning| warning.contains("placement")
                        && warning.contains("reported only")
                        && warning.contains("outside SRAM"))
            );
        }
        assert_eq!(
            fs.kind(&bundle.path(oer_build_image_report::FILE)).unwrap(),
            None
        );
    }
}

#[test]
fn only_interrupts_passes_with_its_warning() {
    let fs = bundle_fs();
    let mut bundle = empty_bundle();
    let mut record = empty_record();
    let checks = Gates {
        enforced: Enforced::Only([Check::Interrupts].into()),
        ..Gates::of(&[Check::Interrupts])
    };
    let warning = "hart 0's interrupt stack is conditional on the nesting rule";
    let mut result = outcome(&[("interrupts", CheckResult::Passed)]);
    result.warnings.push(warning.into());
    apply_outcome(
        &fs,
        &checks,
        CheckedElf::Runtime,
        result,
        &mut bundle,
        &mut record,
    )
    .unwrap();
    assert_eq!(record.analyzed.warnings(), [warning]);
    assert_eq!(
        record.analyzed.gates[0].verdict.result(),
        CheckResult::Passed
    );
}

#[test]
fn only_all_enforces_the_callers_audit() {
    for enforced in [
        Enforced::All,
        Enforced::Only([Check::Stack, Check::Placement, Check::Interrupts].into()),
        Enforced::Reported,
    ] {
        let fs = bundle_fs();
        let mut bundle = empty_bundle();
        let mut record = empty_record();
        let all = enforced == Enforced::All;
        let checks = Gates {
            enforced,
            audit: Some(Box::new(|_| Ok(()))),
            ..Gates::default()
        };
        let results = [("audit", CheckResult::Failed("audit failed".into()))];
        let result = apply_outcome(
            &fs,
            &checks,
            CheckedElf::Runtime,
            outcome(&results),
            &mut bundle,
            &mut record,
        );
        assert_eq!(result.is_err(), all);
        assert_eq!(record.analyzed.warnings().is_empty(), all);
        assert_eq!(record.analyzed.gates[0].verdict.result(), results[0].1);
    }
}

#[test]
fn a_failed_stack_check_is_reported_unless_the_gates_enforce_it() {
    let fs = bundle_fs();
    let results = [("stack", CheckResult::Failed("unresolved sites".into()))];
    let checks = Gates {
        enforced: Enforced::Only([Check::Frames].into()),
        ..requested(false)
    };
    let mut bundle = empty_bundle();
    let mut record = empty_record();
    apply_outcome(
        &fs,
        &checks,
        CheckedElf::Runtime,
        outcome(&results),
        &mut bundle,
        &mut record,
    )
    .unwrap();
    assert!(
        record
            .analyzed
            .warnings()
            .iter()
            .any(|warning| warning.contains("unresolved sites")),
        "{:?}",
        record.analyzed.warnings()
    );
}
