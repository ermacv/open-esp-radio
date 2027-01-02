//! The inventory run behind `cargo registers check inventory`: Blobray's
//! `register-accesses`, under the RISC-V integer calling convention and
//! with the constants callees return taken at their calls, over
//! every pinned vendor binary inside the publication's owned MMIO ranges,
//! compared with the register model ([`super`]). Reports are written before
//! returning an error for used reserved or absent bits; unknown bits remain separate.
use super::{self as inventory, Region};
use crate::Result;
use oer_analysis_blobray_application::{
    in_process::Executable,
    library::{self, Assumptions},
};
use oer_analysis_blobray_domain::ImageRegion;
use oer_analysis_riscv_model::{AnalysisResources, AnalysisUsage, CallAbi, Error, ErrorCode};
use oer_build_repository_checkout::Checkout;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// The pinned vendor binaries of a chip: each as the report names it and
/// as the analysis reads it.
struct Binaries {
    inputs: Vec<inventory::uses::Input>,
    executables: Vec<Executable>,
}

/// Every pinned vendor binary of `chip`, in pin order, each read by its
/// record's set where it declares none. Firmware outputs are applications
/// linked from these binaries, and sources are not code.
fn inputs(ctx: &Checkout, chip: &str) -> Result<Binaries> {
    let mut inputs = Vec::new();
    let mut executables = Vec::new();
    for pinned in oer_build_pins_artifacts::artifacts::pinned(&ctx.root, chip)? {
        if pinned.firmware {
            continue;
        }
        let bytes = fs::read(&pinned.path)?;
        if !oer_analysis_elf::is_binary(&bytes) {
            continue;
        }
        let executable = Executable::reading(
            bytes,
            oer_analysis_blobray_application::sets::undeclared(pinned.isa.as_deref())?,
        );
        inputs.push(inventory::uses::Input {
            role: pinned.id,
            sha256: executable.id().clone(),
            isa: pinned.isa,
        });
        executables.push(executable);
    }
    if inputs.is_empty() {
        return Err(format!("no pinned vendor binary for {chip}").into());
    }
    Ok(Binaries {
        inputs,
        executables,
    })
}

/// Analyze typed accesses and fold them into words as each record arrives.
fn accesses(
    chip: &str,
    signatures: &oer_analysis_blobray_application::signatures::Signatures,
    binaries: &Binaries,
    regions: &[Region],
    declared: &std::collections::BTreeMap<u32, inventory::DeclaredWord>,
    arrays: &[Vec<u32>],
) -> Result<(inventory::uses::Report, AnalysisResources)> {
    let Binaries {
        inputs,
        executables,
    } = binaries;
    eprintln!(
        "register-inventory: analyzing every function of {} vendor binaries",
        inputs.len()
    );
    // The same assumptions and resource bounds as the CLI invocation the
    // report prints: the register-inventory profile, the chip's signatures,
    // --abi riscv-integer --call-summaries, and each record's --isa.
    let assumptions = Assumptions {
        functions: &[],
        symbolic_stores: false,
        pointer_chains: false,
        abi: Some(CallAbi::RiscvInteger),
        call_summaries: true,
        signatures: Some(signatures),
        read_only: &[],
        declarations: &[],
        call_results: &[],
    };
    let ranges: Vec<_> = regions
        .iter()
        .map(|r| ImageRegion {
            start: r.start,
            length: u64::from(r.end - r.start),
        })
        .collect();
    let profile = inventory::uses::PROFILE;
    let limits = inventory::uses::LIMITS;
    let mut control = oer_analysis_riscv_model::Work::new(limits.work_units);
    let mut check =
        inventory::uses::Accumulator::new(chip, inputs, assumptions, regions, declared, arrays)?;
    let (summary, limited) = library::register_accesses(
        executables,
        assumptions,
        &ranges,
        &oer_analysis_blobray_application::sets::Riscv,
        &mut control,
        &mut |record, _| {
            check
                .observe(record)
                .map_err(|error| Error::new(ErrorCode::InvalidRequest, error.to_string()))
        },
    )?;
    let origins = library::origins_of_parameters(
        executables,
        assumptions,
        &check.parameters(),
        &oer_analysis_blobray_application::sets::Riscv,
        &mut control,
    )?;
    check.settle(&origins)?;
    let resources = AnalysisResources::new(
        profile,
        limits,
        AnalysisUsage {
            work_units: control.spent(),
        },
        limited,
    );
    Ok((check.finish(summary), resources))
}

/// Build the inventory of `chip` into `output`, by default
/// `target/register-inventory/<chip>`.
pub fn run(ctx: &Checkout, chip: &str, output: Option<PathBuf>) -> Result<()> {
    oer_build_pins_artifacts::artifacts::project::Project::new(&ctx.root, chip)?;
    let directory = output.unwrap_or_else(|| ctx.root.join("target/register-inventory").join(chip));
    fs::create_dir_all(&directory)?;
    let binaries = inputs(ctx, chip)?;
    let (registers, regions) = inventory::model(&ctx.root, chip)?;
    let file = inventory::uses::signatures_file(chip);
    let signatures = fs::read_to_string(ctx.root.join(&file)).map_err(|error| {
        format!(
            "{file}: {error}; `cargo registers signatures --chip {chip}` makes it \
             (build/registers/generate/README.md)"
        )
    })?;
    let signatures = oer_analysis_blobray_application::signatures::Signatures::parse(&signatures)?;
    let (mut report, resources) = accesses(
        chip,
        &signatures,
        &binaries,
        &regions,
        &inventory::declared_words(&registers),
        &inventory::arrays(&registers),
    )?;
    let cited: BTreeSet<inventory::Function> =
        oer_build_pins_artifacts::provenance::registered(&ctx.root, chip)?
            .into_iter()
            .map(|entry| (entry.artifact, entry.symbol))
            .collect();
    report.prioritize(&cited);
    write_report(
        &oer_host_os_files::Host,
        &directory,
        chip,
        &report,
        &resources,
    )
}

/// The inventory's two reports and its verdict over them.
pub(super) struct Reports {
    /// `report.txt`.
    pub(super) text: String,
    /// `report.json`.
    pub(super) json: String,
    /// What the inventory answers once both are written: a refusal names
    /// its report in the directory they are written to.
    pub(super) verdict: std::result::Result<(), String>,
}

/// The reports of `report` on `chip`, to be written to `directory`, and
/// the verdict over them.
pub(super) fn reports(
    directory: &Path,
    chip: &str,
    report: &inventory::uses::Report,
    resources: &AnalysisResources,
) -> Result<Reports> {
    let text = report.render(chip);
    let json = serde_json::to_string_pretty(
        &serde_json::json!({"analysis_resources": resources, "chip": chip, "check": report}),
    )?;
    let summary = &report.corpus.summary;
    let verdict = if !summary.signature_conflicts.is_empty() {
        Err(format!(
            "{} signature conflicts; full report: {}",
            summary.signature_conflicts.len(),
            directory.join("report.json").display()
        ))
    } else if !summary.signature_audit_incomplete.is_empty() {
        Err(format!(
            "{} incomplete signature audits; full report: {}",
            summary.signature_audit_incomplete.len(),
            directory.join("report.json").display()
        ))
    } else if report.violations() != 0 {
        Err(format!(
            "vendor uses reserved or absent bits in {} MMIO words; see {}",
            report.violations(),
            directory.join("report.txt").display()
        ))
    } else {
        Ok(())
    };
    Ok(Reports {
        text,
        json,
        verdict,
    })
}

/// Write the [`reports`] of `report` to `directory` in `fs`, then answer
/// their verdict: a refusal comes only after both reports are written.
pub(super) fn write_report(
    fs: &dyn oer_host_os_files::FileSystem,
    directory: &Path,
    chip: &str,
    report: &inventory::uses::Report,
    resources: &AnalysisResources,
) -> Result<()> {
    let reports = reports(directory, chip, report, resources)?;
    for (name, contents) in [
        ("report.txt", &reports.text),
        ("report.json", &reports.json),
    ] {
        crate::host::write(fs, &directory.join(name), contents)?;
    }
    print!(
        "{}",
        reports
            .text
            .lines()
            .take(5)
            .map(|l| format!("{l}\n"))
            .collect::<String>()
    );
    println!("report: {}", directory.join("report.txt").display());
    Ok(reports.verdict?)
}
