//! Public-header ABI facts for Blobray's signature contract. This consumer
//! neither decodes instructions nor narrows dataflow itself. The four-field
//! function format follows #303; per-header hashes and the complete corpus
//! stay in the companion provenance document.
mod ast;
mod cases;
mod corpus;
mod headers;
mod source;
mod types;

use crate::Result;
use oer_tools_repository_checkout::Checkout;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::PathBuf,
};

/// Inputs for `cargo registers signatures`. The configuration is explicit:
/// declarations are interpreted under that sdkconfig, never the host ABI.
pub struct Options {
    pub chip: String,
    pub idf: PathBuf,
    pub sdkconfig: PathBuf,
    pub libc_include: Option<PathBuf>,
    pub clang: OsString,
    pub check: bool,
    pub output: Option<PathBuf>,
}

#[derive(Serialize)]
struct Provenance<'a> {
    schema: u32,
    chip: &'a str,
    esp_idf_revision: &'a str,
    abi: &'a str,
    sdkconfig_sha256: String,
    /// Names/paths refer to the source tree; no machine-specific absolute
    /// cache or tool paths enter the generated facts.
    headers: &'a BTreeMap<String, String>,
    corpus: &'a [corpus::Input],
}

fn write(path: &std::path::Path, content: &str, check: bool) -> Result<()> {
    if check {
        if fs::read_to_string(path)? != content {
            return Err(format!("{} is stale; regenerate signatures", path.display()).into());
        }
    } else {
        fs::write(path, content)?;
    }
    Ok(())
}

/// The signature tests' recorded compiler trees, relative to the
/// repository root.
pub const FIXTURES: &str = "tools/registers/generate/src/signatures/fixtures";

/// Record the signature tests' compiler trees again with `clang` into
/// `directory` (`cargo registers signature-fixtures` names the checkout's
/// [`FIXTURES`]). The compiler starts under `parent`.
pub fn record_fixtures(
    parent: oer_tools_os_process::Parent,
    clang: &std::ffi::OsStr,
    directory: &std::path::Path,
) -> Result<()> {
    headers::record_cases(parent, clang, directory)
}

/// Capture all externally linked named call targets in every pinned binary,
/// qualify their prototypes against the pinned ESP-IDF headers and publish
/// only supported, unambiguous facts. Reports and raw captures stay ignored.
/// Git and Blobray start under `parent`.
pub fn run(parent: oer_tools_os_process::Parent, ctx: &Checkout, options: Options) -> Result<()> {
    if options.chip != "esp32s31" {
        return Err("signature generation supports esp32s31".into());
    }
    let manifest = oer_tools_pins_artifacts::Manifest::load(&ctx.root, &options.chip)?;
    let revision = match manifest.source("esp-idf")? {
        oer_tools_pins_artifacts::Source::Fetched(source) => source.revision.as_deref(),
        oer_tools_pins_artifacts::Source::Firmware(_) => None,
    }
    .ok_or("ESP-IDF has no revision pin")?;
    let actual =
        oer_tools_repository_checkout::git::text(parent, &options.idf, ["rev-parse", "HEAD"])?;
    if actual != revision {
        return Err(format!("ESP-IDF is {actual}, pinned revision is {revision}").into());
    }
    let output = options.output.clone().unwrap_or_else(|| {
        ctx.root
            .join("target/register-signatures")
            .join(&options.chip)
    });
    fs::create_dir_all(&output)?;
    let config_hash = oer_tools_os_durable::sha256_file(&options.sdkconfig)?;
    let corpus = corpus::capture(parent, ctx, &options.chip, &output)?;
    let names: BTreeSet<_> = corpus.calls.keys().cloned().collect();
    let findings = headers::inspect(parent, &options, &names, revision, &output)?;
    let mut reasons = BTreeMap::<String, usize>::new();
    let mut uncovered = BTreeMap::new();
    for name in &names {
        if findings.signatures.contains_key(name) {
            continue;
        }
        let (reason, details) = if let Some(reasons) = findings.unsupported.get(name) {
            (
                "unsupported-prototype",
                reasons.iter().cloned().collect::<Vec<_>>(),
            )
        } else if let Some(headers) = findings.failed_candidates.get(name) {
            (
                "header-context-unresolved",
                headers.iter().cloned().collect(),
            )
        } else if findings.mentioned.contains(name) {
            ("no-qualified-declaration", Vec::new())
        } else {
            ("no-header-identifier", Vec::new())
        };
        *reasons.entry(reason.into()).or_default() += 1;
        uncovered.insert(
            name.clone(),
            serde_json::json!({"reason":reason,"details":details}),
        );
    }
    let report = serde_json::json!({
        "schema": 1, "chip": options.chip, "revision": revision, "corpus": corpus,
        "covered": findings.signatures.len(), "uncovered_by_reason": reasons,
        "uncovered": uncovered, "failed_header_contexts": findings.failed_contexts,
        "conflicting_declarations": findings.conflicts,
    });
    fs::write(
        output.join("coverage.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    println!(
        "{}: {} of {} named callees have qualified header contracts; {} have no captured code bytes",
        options.chip,
        findings.signatures.len(),
        names.len(),
        corpus.without_definition.len()
    );
    println!("report: {}", output.join("coverage.json").display());
    if !findings.conflicts.is_empty() {
        return Err("header contracts disagree; see coverage.json, no facts written".into());
    }
    if findings.signatures.is_empty() {
        return Err("no qualified header contracts, no facts written".into());
    }
    let mut facts = format!(
        "# SPDX-License-Identifier: Apache-2.0\n# Generated ABI facts from Espressif ESP-IDF {revision}; no source code is copied.\n# Regenerate with cargo registers signatures; see tools/registers/generate/README.md.\n# arguments counts occupied RV32 a-register words, capped at eight (not C parameters).\n# Context: the companion provenance document records sdkconfig and header hashes.\n"
    );
    #[derive(Serialize)]
    struct One<'a> {
        function: [&'a headers::Signature; 1],
    }
    for signature in findings.signatures.values() {
        facts.push_str(&format!("\n# Header-SHA256: {}\n", signature.sha256));
        facts.push_str(&toml::to_string(&One {
            function: [signature],
        })?);
    }
    if oer_tools_os_durable::sha256_file(&options.sdkconfig)? != config_hash
        || oer_tools_repository_checkout::git::text(parent, &options.idf, ["rev-parse", "HEAD"])?
            != revision
    {
        return Err("source revision or sdkconfig changed during generation".into());
    }
    source::verify(parent, &options.idf, &findings.headers, revision)?;
    let provenance = Provenance {
        schema: 1,
        chip: &options.chip,
        esp_idf_revision: revision,
        abi: "riscv32-ilp32-integer",
        sdkconfig_sha256: config_hash,
        headers: &findings.headers,
        corpus: &corpus.inputs,
    };
    let ledger = format!(
        "# SPDX-License-Identifier: Apache-2.0\n# Generated provenance of the ESP-IDF header ABI facts.\n{}",
        toml::to_string_pretty(&provenance)?
    );
    let directory = ctx
        .root
        .join("chips")
        .join(&options.chip)
        .join("vendor/facts");
    fs::create_dir_all(&directory)?;
    write(
        &directory.join("idf-function-signatures.toml"),
        &facts,
        options.check,
    )?;
    write(
        &directory.join("idf-function-signatures.provenance.toml"),
        &ledger,
        options.check,
    )?;
    println!(
        "signature facts {}",
        if options.check { "verified" } else { "written" }
    );
    Ok(())
}

#[cfg(test)]
mod tests;
