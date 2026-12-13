use super::*;
use oer_tools_os_durable::{FileSystem, Kind, Memory, Operation};

#[test]
fn the_repository_directory_is_this_package() {
    assert!(env!("CARGO_MANIFEST_DIR").ends_with("tools/image/build"));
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
fn every_chip_with_images_names_its_flash_map() {
    let profiles = oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_tools_chip_profile::Profile::tracked(id).unwrap())
        .collect::<Vec<_>>();
    assert!(!profiles.is_empty());
    for profile in profiles {
        let flash = profile.facts.flash.unwrap();
        assert!(
            flash.bootloader < flash.partition_table && flash.partition_table < flash.application
        );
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
        interrupts: Some(oer_tools_image_checks::interrupts::Required::Product),
        panics: false,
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
fn empty_bundle() -> oer_tools_image_bundle::ImageBundle {
    let profile = oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_tools_chip_profile::Profile::tracked(id).unwrap())
        .find(|profile| profile.facts.flash.is_some())
        .unwrap();
    let flash = profile.facts.flash.clone().unwrap();
    oer_tools_image_bundle::ImageBundle::new(Path::new("/bundle"), &profile, flash, package_build())
}

/// A test build's record: no memory, an analysis without a gate yet.
fn empty_record() -> crate::sizes::Building {
    let mut record = crate::sizes::record_of(oer_tools_image_report::Provenance {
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
        purpose: oer_tools_image_bundle::Purpose::Analysis,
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
fn written_gates(record: &oer_tools_image_report::Report) -> &[oer_tools_image_report::Gate] {
    match &record.analysis {
        oer_tools_image_report::Analysis::Analyzed(analyzed) => &analyzed.gates,
        oer_tools_image_report::Analysis::NotAnalyzed { reason } => {
            panic!("the record was not analysed: {reason}")
        }
    }
}

/// The build of a test's bundle: a package with its defaults.
pub(crate) fn package_build() -> oer_tools_image_bundle::Build {
    oer_tools_image_bundle::Build::Package(oer_tools_image_bundle::BuildChoice {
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
        fs.kind(&bundle.path(oer_tools_image_report::FILE)).unwrap(),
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
    let written: oer_tools_image_report::Report =
        serde_json::from_slice(&fs.read(&bundle.path(oer_tools_image_report::FILE)).unwrap())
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
        fs.kind(&bundle.path(oer_tools_image_report::FILE)).unwrap(),
        None
    );
}

#[test]
fn runtime_checks_refuse_requested_link_time_gates() {
    // The refusal comes before anything is read: the paths name nothing.
    let spec = ImageSpec {
        purpose: oer_tools_image_bundle::Purpose::Flash,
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
        let error = super::check(oer_tools_os_process::Parent::test_owner(), &spec, check)
            .unwrap_err()
            .to_string();
        assert!(error.contains("runtime check"), "{error}");
    }
}

/// The repository's root in a test's file system.
pub(crate) const ROOT: &str = "/repository";

/// Every tracked chip profile with a flash map for its images.
pub(crate) fn flash_profiles() -> Vec<oer_tools_chip_profile::Profile> {
    let profiles = oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_tools_chip_profile::Profile::tracked(id).unwrap())
        .filter(|profile| profile.facts.flash.is_some())
        .collect::<Vec<_>>();
    assert!(!profiles.is_empty());
    profiles
}

/// The partition table CSV a tracked chip's flash map names at `path`,
/// from the source.
fn partition_table_text(path: &str) -> &'static str {
    match path {
        "chips/esp32s31/facts/partitions/applications.csv" => {
            include_str!("../../../../chips/esp32s31/facts/partitions/applications.csv")
        }
        other => panic!("the partition table {other:?} of a tracked chip is not in the test"),
    }
}

/// A repository at [`ROOT`] holding the partition table of every chip of
/// [`flash_profiles`], at its flash map's path.
pub(crate) fn partition_tables() -> Memory {
    let fs = Memory::new();
    for profile in flash_profiles() {
        let path = profile.facts.flash.unwrap().partitions;
        fs.put(
            &Path::new(ROOT).join(&path),
            partition_table_text(&path).as_bytes(),
        )
        .unwrap();
    }
    fs
}

/// Hand `profile`'s partition table to espflash, which reads it from a
/// path alone (`IdfBootloaderFormat::new`): the CSV's bytes from the
/// source in a memfd of this process, which `profile`'s flash map then
/// names as `/proc/self/fd/<n>` (an absolute path, so a root joined to it
/// leaves it as it is), and in `fs` at that path for the pipeline's own
/// reads. The memfd lives while the returned file does: the caller holds
/// it until its encode returns. Linux's `/proc` is the one thing of the
/// host it reaches.
pub(crate) fn held_partition_table(
    fs: &Memory,
    profile: &mut oer_tools_chip_profile::Profile,
) -> std::fs::File {
    use std::{io::Write as _, os::fd::AsRawFd as _};
    let flash = profile.facts.flash.as_mut().unwrap();
    let text = partition_table_text(&flash.partitions);
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create("partition-table", rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(text.as_bytes()).unwrap();
    flash.partitions = format!("/proc/self/fd/{}", memory.as_raw_fd());
    fs.put(Path::new(&flash.partitions), text.as_bytes())
        .unwrap();
    memory
}

/// The files of a repository whose tree a test reads whole, by their
/// paths below its root: every tracked chip file, the peer chip's flash
/// map, the partition tables and the catalog's manifests.
fn repository_files() -> impl Iterator<Item = (&'static str, &'static str)> {
    oer_chips_family_facts::tracked::FILES
        .iter()
        .copied()
        .chain([
            (
                "chips/esp32c5/facts/flash.toml",
                include_str!("../../../../chips/esp32c5/facts/flash.toml"),
            ),
            (
                "chips/esp32c5/facts/partitions/applications.csv",
                include_str!("../../../../chips/esp32c5/facts/partitions/applications.csv"),
            ),
            (
                "chips/esp32s31/facts/partitions/applications.csv",
                include_str!("../../../../chips/esp32s31/facts/partitions/applications.csv"),
            ),
            (
                "tools/lab/peers/esp32c5-wifi-injector/firmware.toml",
                include_str!("../../../lab/peers/esp32c5-wifi-injector/firmware.toml"),
            ),
            (
                "tools/vendor/references/esp32c5/ble-scan-request-counter/firmware.toml",
                include_str!(
                    "../../../vendor/references/esp32c5/ble-scan-request-counter/firmware.toml"
                ),
            ),
            (
                "tools/vendor/references/esp32s31/ble-scan-reference/firmware.toml",
                include_str!(
                    "../../../vendor/references/esp32s31/ble-scan-reference/firmware.toml"
                ),
            ),
            (
                "tools/vendor/references/esp32s31/ieee802154-reference/firmware.toml",
                include_str!(
                    "../../../vendor/references/esp32s31/ieee802154-reference/firmware.toml"
                ),
            ),
            (
                "tools/vendor/references/esp32s31/phy-tracking-reference/firmware.toml",
                include_str!(
                    "../../../vendor/references/esp32s31/phy-tracking-reference/firmware.toml"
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
        let written: oer_tools_image_report::Report =
            serde_json::from_slice(&fs.read(&bundle.path(oer_tools_image_report::FILE)).unwrap())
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
                ..Gates::all(oer_tools_image_checks::interrupts::Required::Product)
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
                fs.kind(&bundle.path(oer_tools_image_report::FILE)).unwrap(),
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
                ..Gates::all(oer_tools_image_checks::interrupts::Required::Product)
            };
            let results = [
                ("frames", CheckResult::Passed),
                ("panics", CheckResult::Passed),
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
            if checks.enforced.requires(oer_tools_image_checks::STACK) {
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
            fs.kind(&bundle.path(oer_tools_image_report::FILE)).unwrap(),
            None
        );
    }
}

#[test]
fn only_interrupts_passes_with_the_executor_invariant_warning() {
    let fs = bundle_fs();
    let mut bundle = empty_bundle();
    let mut record = empty_record();
    let checks = Gates {
        enforced: Enforced::Only([Check::Interrupts].into()),
        ..Gates::of(&[Check::Interrupts])
    };
    let warning = "hart 0's interrupt stack is conditional on the executor invariant";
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
