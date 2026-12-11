//! Capture named calls with Blobray. ELF supplies only the names to ask for;
//! the existing ELF view remains the sole binary reader. Data/absolute
//! names are candidates too: only Blobray decides whether a call targets one.
use crate::Result;
use oer_tools_analysis_elf::SymbolKind;
use oer_tools_analysis_riscv_model::{AnalysisResources, OperationLimits};

/// The corpus run's name in its report, which the child Blobray is given.
const PROFILE: &str = "signature-corpus";

/// The work the child Blobray may spend on the corpus: 10⁹ units, a bound on
/// a run rather than a measured need.
const LIMITS: OperationLimits = OperationLimits {
    work_units: 1_000_000_000,
};
use oer_tools_repository_checkout::Checkout;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Input {
    pub role: String,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Caller {
    sites: Vec<Site>,
}
#[derive(Deserialize)]
struct Site {
    target: String,
}
#[derive(Deserialize)]
struct Document {
    analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    schema: u32,
    inputs: Vec<Input>,
    abi: Option<String>,
    call_summaries: bool,
    symbols: Vec<String>,
    callers: Vec<Caller>,
    blocked: Vec<serde_json::Value>,
    partial: u64,
    partial_causes: serde_json::Value,
    gaps: u64,
}

#[derive(Debug, Serialize)]
pub(super) struct Corpus {
    pub analysis_resources: AnalysisResources,
    pub inputs: Vec<Input>,
    pub partial: u64,
    pub partial_causes: serde_json::Value,
    pub blocked: usize,
    pub gaps: u64,
    pub callers: usize,
    pub named_sites: usize,
    /// Externally linked named targets, including targets defined in another
    /// member/pin of this same corpus. A signature can constrain either.
    pub calls: BTreeMap<String, usize>,
    /// Targets without defined code bytes in the captured pins; absolute
    /// import symbols do not establish a captured implementation.
    pub without_definition: BTreeSet<String>,
}

pub(super) fn capture(
    parent: oer_tools_os_process::Parent,
    ctx: &Checkout,
    chip: &str,
    output: &Path,
) -> Result<Corpus> {
    let mut inputs = Vec::new();
    let mut names = BTreeSet::new();
    let mut defined = BTreeSet::new();
    let mut undeclared = Vec::new();
    for pin in oer_tools_pins_artifacts::artifacts::pinned(&ctx.root, chip)? {
        if pin.firmware {
            continue;
        }
        let bytes = fs::read(&pin.path)?;
        if !oer_tools_analysis_elf::is_binary(&bytes) {
            continue;
        }
        inputs.push(Input {
            role: pin.id.clone(),
            sha256: oer_tools_os_durable::sha256_bytes(&bytes),
        });
        // An archive's members, or the one file of either kind (a pinned
        // ROM is an executable): each read at its symbols' places.
        let mut read = |elf: &oer_tools_analysis_elf::Contents<'_>| {
            let executable: BTreeMap<_, _> = elf
                .sections()
                .filter(|s| s.executable && !s.data.is_empty())
                .map(|s| (s.index, s.data.len() as u64))
                .collect();
            for symbol in elf.symbols().filter(|s| s.global) {
                let code = match symbol.place {
                    oer_tools_analysis_elf::Place::InSection { section, offset } => {
                        executable.get(&section).is_some_and(|size| offset < *size)
                    }
                    oer_tools_analysis_elf::Place::ThreadLocal { .. }
                    | oer_tools_analysis_elf::Place::Outside { .. }
                    | oer_tools_analysis_elf::Place::Absolute
                    | oer_tools_analysis_elf::Place::Common
                    | oer_tools_analysis_elf::Place::Undefined => false,
                };
                if !symbol.name.is_empty() {
                    names.insert(symbol.name.to_owned());
                }
                // An absolute import can have a defined symbol without a
                // captured body. Bytes, not SHN_ABS, establish a definition.
                if code && matches!(symbol.kind, SymbolKind::Text | SymbolKind::Unknown) {
                    defined.insert(symbol.name.to_owned());
                }
            }
        };
        match oer_tools_analysis_elf::File::read(&bytes)? {
            oer_tools_analysis_elf::File::Archive(archive) => {
                for member in archive.members() {
                    let member = member.map_err(|not| format!("{}: {not}", pin.path.display()))?;
                    read(member.object.contents());
                }
            }
            oer_tools_analysis_elf::File::Object(object) => read(object.contents()),
            oer_tools_analysis_elf::File::Executable(image) => read(image.contents()),
        }
        if let Some(isa) = pin.isa {
            undeclared.push((pin.id, isa));
        }
    }
    if inputs.is_empty() || names.is_empty() {
        return Err(format!("no pinned binary/function corpus for {chip}").into());
    }
    let names: Vec<_> = names.into_iter().collect();
    let host = oer_tools_repository_toolchain::workspace::build(
        parent,
        &ctx.root,
        "oer-tools-vendor-blobray",
        "oer-tools-vendor-blobray",
    )?;
    let mut command = ctx.command(host);
    command.args([
        "call-arguments",
        "--analysis-profile",
        PROFILE,
        "--format",
        "json",
        "--abi",
        "riscv-integer",
        "--call-summaries",
        "--max-work-units",
        &LIMITS.work_units.to_string(),
    ]);
    for input in &inputs {
        command
            .arg("--input")
            .arg(format!("{}=pin:{chip}/{}", input.role, input.role));
    }
    // An input that declares no architecture is read by its record's set.
    for (role, isa) in &undeclared {
        command.arg("--isa").arg(format!("{role}={isa}"));
    }
    for name in &names {
        command.arg("--symbol").arg(name);
    }
    fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    // Blobray writes the capture plainly; a capture that fails or is cut
    // short is written again by the next run.
    let path = output.join("calls.json");
    eprintln!(
        "signatures: every named call of {} pinned {chip} binaries",
        inputs.len()
    );
    command
        .stdout(fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?);
    if !oer_tools_os_process::owned::Child::spawn(parent, &mut command)?
        .wait()?
        .success()
    {
        return Err(format!("Blobray call capture failed; see {}", path.display()).into());
    }
    let document: Document = serde_json::from_slice(
        &fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?,
    )?;
    finish(document, inputs, &names, &defined)
}

fn finish(
    document: Document,
    inputs: Vec<Input>,
    names: &[String],
    defined: &BTreeSet<String>,
) -> Result<Corpus> {
    if document.schema != 8
        || document.analysis_resources.limits.operation != LIMITS
        || document.inputs != inputs
        || document.symbols != names
        || document.abi.as_deref() != Some("riscv-integer")
        || !document.call_summaries
    {
        return Err(
            "call-arguments schema, pins, names, ABI or work limit differ from the requested full corpus"
                .into(),
        );
    }
    let mut calls = BTreeMap::new();
    for caller in &document.callers {
        for site in &caller.sites {
            *calls.entry(site.target.clone()).or_default() += 1;
        }
    }
    let without_definition = calls
        .keys()
        .filter(|name| !defined.contains(*name))
        .cloned()
        .collect();
    let named_sites = calls.values().sum();
    Ok(Corpus {
        analysis_resources: document.analysis_resources,
        inputs,
        partial: document.partial,
        partial_causes: document.partial_causes,
        blocked: document.blocked.len(),
        gaps: document.gaps,
        callers: document.callers.len(),
        named_sites,
        calls,
        without_definition,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_analysis_riscv_model::{
        AnalysisLimited, AnalysisUsage, FunctionLimits, LimitReason, LocalBudgetScope,
    };

    /// The child's document of a run under `limits`, which reports one
    /// limited function.
    fn document(limits: OperationLimits) -> (Document, AnalysisResources) {
        let mut function = FunctionLimits::default();
        let reason = LimitReason::LocalBudget(LocalBudgetScope::ArgumentSummary);
        function.event(reason);
        function.result(&[reason]);
        let mut limited = AnalysisLimited::default();
        limited.function(&function);
        let resources =
            AnalysisResources::new(PROFILE, limits, AnalysisUsage { work_units: 123 }, limited);
        let document = Document {
            analysis_resources: resources.clone(),
            schema: 8,
            inputs: vec![],
            abi: Some("riscv-integer".into()),
            call_summaries: true,
            symbols: vec![],
            callers: vec![],
            blocked: vec![],
            partial: 0,
            partial_causes: serde_json::json!({}),
            gaps: 0,
        };
        (document, resources)
    }

    #[test]
    fn corpus_preserves_the_child_resource_document_without_recounting() {
        let (document, resources) = document(LIMITS);
        let corpus = finish(document, vec![], &[], &BTreeSet::new()).unwrap();
        assert_eq!(corpus.analysis_resources, resources);
        let json = serde_json::to_value(corpus).unwrap();
        assert_eq!(
            json["analysis_resources"],
            serde_json::to_value(resources).unwrap()
        );
    }

    #[test]
    fn a_child_that_ran_under_another_work_limit_is_refused() {
        for work_units in [LIMITS.work_units - 1, LIMITS.work_units + 1] {
            let (document, _) = document(OperationLimits { work_units });
            let error = finish(document, vec![], &[], &BTreeSet::new())
                .map(|_| ())
                .unwrap_err()
                .to_string();
            assert!(error.contains("work limit"), "{work_units}: {error}");
        }
    }
}
