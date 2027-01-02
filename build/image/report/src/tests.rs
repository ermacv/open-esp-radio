use super::*;

fn record(analysis: Analyzed) -> Report {
    Report {
        provenance: Provenance {
            commit: "commit".into(),
            dirty: false,
            rustc: "rustc".into(),
            chip: "chip".into(),
            package: "image".into(),
            binary: "image".into(),
            target: "rv32".into(),
            profile: "firmware".into(),
            profile_settings: "opt-level=3".into(),
            features: Vec::new(),
            default_features: true,
            instrumentation: Vec::new(),
            purpose: Purpose::Analysis,
            layout_seed: None,
            configuration_sha256: BTreeMap::new(),
            stack_policy: "stack.toml".into(),
            stack_policy_sources: BTreeMap::new(),
            flags: BTreeMap::new(),
        },
        memory: Sizes {
            type_min_bytes: memory::TYPE_MIN_BYTES,
            elfs: BTreeMap::from([("runtime".into(), memory::Measurements::default())]),
            image_files: BTreeMap::new(),
            embedded_payloads: Vec::new(),
        },
        analysis,
        steps: vec![steps::Step {
            name: "runtime: cargo build".into(),
            took: std::time::Duration::from_millis(320),
        }],
    }
}

fn gate(check: &str, verdict: Verdict) -> Gate {
    Gate {
        elf: CheckedElf::Runtime,
        check: check.into(),
        verdict,
    }
}

#[test]
fn a_record_reads_back_as_it_was_written() {
    for analysis in [
        Analyzed {
            gates: vec![
                gate("stack", Verdict::Passed(Pass::Holds)),
                gate(
                    "copies",
                    Verdict::ReportOnly(Finding::Failed("a copy".into())),
                ),
            ],
            warnings: vec!["a partial bound".into()],
            parts: Vec::new(),
        },
        Analyzed::default(),
    ] {
        let written = record(analysis);
        let bytes = written.to_bytes().unwrap();
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(Report::from_bytes(&bytes).unwrap(), written);
    }
}

#[test]
fn another_format_threshold_or_no_elf_is_refused() {
    let mut other = serde_json::to_value(record(Analyzed::default())).unwrap();
    other["another"] = 1.into();
    let error = Report::from_bytes(&serde_json::to_vec(&other).unwrap())
        .unwrap_err()
        .to_string();
    assert!(error.ends_with("build the image again"), "{error}");
    let mut threshold = record(Analyzed::default());
    threshold.memory.type_min_bytes += 1;
    assert!(Report::from_bytes(&threshold.to_bytes().unwrap()).is_err());
    let mut empty = record(Analyzed::default());
    empty.memory.elfs.clear();
    assert!(Report::from_bytes(&empty.to_bytes().unwrap()).is_err());
}

#[test]
fn a_verdict_is_what_the_check_found_and_whether_it_is_enforced() {
    use Enforcement::{Enforced, ReportedOnly};
    let cases = [
        (CheckResult::Passed, Enforced, Verdict::Passed(Pass::Holds)),
        (
            CheckResult::Passed,
            ReportedOnly,
            Verdict::Passed(Pass::Holds),
        ),
        (
            CheckResult::NotApplicable("no harts".into()),
            Enforced,
            Verdict::Passed(Pass::NotApplicable("no harts".into())),
        ),
        (
            CheckResult::Failed("a hole".into()),
            Enforced,
            Verdict::Refused(Finding::Failed("a hole".into())),
        ),
        (
            CheckResult::Failed("a hole".into()),
            ReportedOnly,
            Verdict::ReportOnly(Finding::Failed("a hole".into())),
        ),
        (
            CheckResult::MissingContract("no map".into()),
            Enforced,
            Verdict::Refused(Finding::MissingContract("no map".into())),
        ),
        (
            CheckResult::MissingContract("no map".into()),
            ReportedOnly,
            Verdict::ReportOnly(Finding::MissingContract("no map".into())),
        ),
    ];
    for (result, enforcement, verdict) in cases {
        let made = Verdict::of(result.clone(), enforcement);
        assert_eq!(made, verdict);
        assert_eq!(made.result(), result);
    }
}

#[test]
fn the_warnings_are_the_gates_that_did_not_apply_or_reported_then_the_checks() {
    let report = record(Analyzed {
        gates: vec![
            gate("stack", Verdict::Passed(Pass::Holds)),
            gate(
                "interrupts",
                Verdict::Passed(Pass::NotApplicable("no table".into())),
            ),
            gate(
                "copies",
                Verdict::ReportOnly(Finding::Failed("a copy".into())),
            ),
            gate("panics", Verdict::Refused(Finding::Failed("a site".into()))),
        ],
        warnings: vec!["a partial bound".into()],
        parts: Vec::new(),
    });
    assert_eq!(
        report.warnings(),
        [
            "check `interrupts` does not apply: no table",
            "check `copies` (Runtime) did not pass (reported only): failed: a copy",
            "a partial bound",
        ]
    );
    // A check that did not pass is broken, whether it stopped the build or not.
    let broken = report.analysis.broken().map(|gate| gate.check.as_str());
    assert_eq!(broken.collect::<Vec<_>>(), ["copies", "panics"]);
    assert!(record(Analyzed::default()).warnings().is_empty());
}

/// The record's order of parts, as the reports' names: a change of the
/// order is a change of this list.
#[test]
fn the_parts_stand_in_the_records_order() {
    let files = Order::ALL.map(Order::file);
    assert_eq!(
        files,
        [
            "cores.txt",
            "interrupt-masks.txt",
            "runtime-stretches.txt",
            "runtime-polls.txt",
            "runtime-frames.txt",
            "interrupt-reachability.txt",
            "interrupt-stack-profile.txt",
            "runtime-sram-reach.txt",
            "runtime-path.txt",
            "interrupt-stack.txt",
            "interrupt-placement.txt",
            "runtime-stack.txt",
            "runtime-reachability.txt",
            "runtime-stack-profile.txt",
            "runtime-indirect-sites.txt",
            "runtime-copies.txt",
            "runtime-futures.txt",
            "runtime-generics.txt",
            "runtime-panics.txt",
            "placement.txt",
            "bootstrap-placement.txt",
            "bootstrap-frames.txt",
            "bootstrap-stack.txt",
            "bootstrap-reachability.txt",
            "bootstrap-stack-profile.txt",
            "bootstrap-indirect-sites.txt",
            "bootstrap-panics.txt",
            "bootstrap-loader.txt",
        ]
    );
    assert!(Order::ALL.is_sorted_by(|a, b| a < b));
}

fn sites(elf: CheckedElf) -> Part {
    Part::IndirectSites {
        elf,
        sites: sites::IndirectSites::default(),
    }
}

fn copies() -> Part {
    Part::Copies {
        copies: copies::Copies {
            entries: Vec::new(),
            roots: None,
            limit: 512,
            sites: Vec::new(),
            paths: Vec::new(),
        },
    }
}

/// A part lands at its place whatever was placed before it: the runtime's
/// indirect sites made after the copies stand before them, the
/// bootstrap's after.
#[test]
fn a_part_is_placed_by_its_order_not_by_its_arrival() {
    let mut parts = Vec::new();
    place(&mut parts, sites(CheckedElf::Bootstrap));
    place(&mut parts, copies());
    place(&mut parts, sites(CheckedElf::Runtime));
    let files: Vec<&str> = parts.iter().map(Part::file).collect();
    assert_eq!(
        files,
        [
            "runtime-indirect-sites.txt",
            "runtime-copies.txt",
            "bootstrap-indirect-sites.txt",
        ]
    );
}
