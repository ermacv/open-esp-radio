//! A contract conflict the library reports is what the command line
//! reports, and the run fails only after its document is written.
use clap::Parser as _;
use oer_tools_analysis_blobray_application::{
    in_process::Executable,
    library::{Assumptions, register_accesses},
};
use oer_tools_analysis_blobray_domain::*;
use oer_tools_analysis_riscv_model::*;

#[test]
fn all_contract_conflicts_are_retained_before_the_cli_reports_failure() {
    use oer_tools_analysis_blobray_application::signatures::Signatures;
    // Assembled by the pinned toolchain from its source beside it
    // (`tests/fixtures/README.md`).
    let object = include_bytes!("../../tests/fixtures/contract_conflicts.o").to_vec();
    let text = ["first_bad", "second_bad"]
        .map(|name| {
            format!(
                "[[function]]\nname='{name}'\narguments=0\nresult='void'\nsource='synthetic.h:1'\n"
            )
        })
        .join("\n");
    let signatures = Signatures::parse(&text).unwrap();
    let memory = WorkingMemory::new(64 << 20).unwrap();
    let mut observations = Vec::new();
    let (summary, _) = register_accesses(
        &[Executable::new(object.clone())],
        Assumptions {
            abi: Some(CallAbi::RiscvInteger),
            call_summaries: true,
            signatures: Some(&signatures),
            ..Default::default()
        },
        &[],
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
        &mut || Ok(()),
        &mut |record, _| {
            observations.push(record.clone());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(summary.functions, 3);
    assert_eq!(summary.signature_conflicts.len(), 3);
    assert!(observations.iter().any(|r| matches!(r, RegisterAccess::Observation { function, .. } if function.name.as_deref() == Some(b"last_good"))));
    assert!(
        summary
            .signature_conflicts
            .iter()
            .all(|c| c.usage.precision == ReadPrecision::Exact)
    );
    assert!(
        summary
            .signature_conflicts
            .iter()
            .all(|c| c.declaration.as_deref() == Some("synthetic.h:1"))
    );
    // The command line on the same object, given the same contracts: the
    // file `--signatures` names is read when the line is parsed, so the
    // parsed contracts take its place.
    let mut cli = super::Cli::try_parse_from([
        "blobray",
        "--format",
        "json",
        "register-accesses",
        "--abi",
        "riscv-integer",
        "--call-summaries",
        "--input",
        "fixture=fixture.o",
    ])
    .unwrap();
    let super::Command::RegisterAccesses { assumptions, .. } = &mut cli.command else {
        panic!("register-accesses");
    };
    assumptions.signatures = Some(Signatures::parse(&text).unwrap());
    let output = super::answer(cli, &[("fixture.o", &object)]);
    assert_eq!(
        output.status,
        1,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let document: oer_tools_analysis_cli::wire::RegisterAccessDocument =
        serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document.summary.functions, 3);
    assert_eq!(
        document.summary.signature_conflicts,
        summary.signature_conflicts
    );
    assert_eq!(document.records, observations);
    assert_eq!(memory.used(), 0);
}
