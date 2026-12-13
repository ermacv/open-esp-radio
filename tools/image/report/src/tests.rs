use super::*;

fn record(analysis: Analysis) -> Report {
    Report {
        schema: SCHEMA,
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
        Analysis::Analyzed(Analyzed {
            gates: vec![
                gate("stack", Verdict::Passed(Pass::Holds)),
                gate(
                    "copies",
                    Verdict::ReportOnly(Finding::Failed("a copy".into())),
                ),
            ],
            warnings: vec!["a partial bound".into()],
            parts: Vec::new(),
        }),
        Analysis::NotAnalyzed {
            reason: "a refresh".into(),
        },
    ] {
        let written = record(analysis);
        let bytes = written.to_bytes().unwrap();
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(Report::from_bytes(&bytes).unwrap(), written);
    }
}

#[test]
fn another_format_threshold_or_no_elf_is_refused() {
    let mut other = serde_json::to_value(record(Analysis::NotAnalyzed {
        reason: "fixture".into(),
    }))
    .unwrap();
    other["schema"] = (SCHEMA + 1).into();
    let error = Report::from_bytes(&serde_json::to_vec(&other).unwrap())
        .unwrap_err()
        .to_string();
    assert!(error.contains("format is not"), "{error}");
    let mut threshold = record(Analysis::NotAnalyzed {
        reason: "fixture".into(),
    });
    threshold.memory.type_min_bytes += 1;
    assert!(Report::from_bytes(&threshold.to_bytes().unwrap()).is_err());
    let mut empty = record(Analysis::NotAnalyzed {
        reason: "fixture".into(),
    });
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
    let report = record(Analysis::Analyzed(Analyzed {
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
    }));
    assert_eq!(
        report.warnings(),
        [
            "check `interrupts` does not apply: no table",
            "check `copies` (Runtime) did not pass (reported only): failed: a copy",
            "a partial bound",
        ]
    );
    assert!(
        record(Analysis::NotAnalyzed {
            reason: "fixture".into()
        })
        .warnings()
        .is_empty()
    );
}
