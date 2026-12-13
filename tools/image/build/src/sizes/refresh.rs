//! Remeasure saved ELF bundles; input directories remain read-only.
use super::FILE;
use crate::Result;
use oer_tools_image_bundle::files;
use oer_tools_image_report::memory::TYPE_MIN_BYTES;
use oer_tools_image_report::{Analysis, Provenance, Report, Sizes};
use oer_tools_os_durable::Kind;
use std::{collections::BTreeMap, path::Path};

/// A saved build's size summary before the record ([`FILE`]) held it.
const LEGACY: &str = "sizes.json";
/// The last format of [`LEGACY`].
const LEGACY_SCHEMA: u64 = 5;

/// Write records of the memory of saved builds in a separate output tree,
/// retaining their original provenance: a record whose analysis is not run
/// again. `root` supplies the original image configuration, not binaries.
/// Every tree is in `fs`.
pub fn refresh(
    parent: oer_tools_os_process::Parent,
    fs: &dyn oer_tools_os_durable::FileSystem,
    input: &Path,
    output: &Path,
    root: &Path,
) -> Result<usize> {
    let input = fs.canonicalize(input)?;
    let output = prospective_path(fs, output)?;
    if output.starts_with(&input) || input.starts_with(&output) {
        return Err("sizes-refresh: input and output trees must be separate".into());
    }
    let count = visit(parent, fs, &input, &output, root)?;
    if count == 0 {
        return Err(format!("no {FILE} or {LEGACY} in {}", input.display()).into());
    }
    Ok(count)
}

/// The provenance a refresh keeps of `old`, a [`LEGACY`] summary of schema 1
/// to [`LEGACY_SCHEMA`] at today's type threshold, which any other is refused. Schemas
/// 1 and 2 did not record the build's instrumentation classes: they are
/// what `metadata` (`cargo metadata` of `root`, the original configuration
/// the refresh is given) declares for the recorded package and features.
/// A later schema keeps the classes it recorded, and `metadata` is not read.
fn source_provenance(
    old: &serde_json::Value,
    metadata: impl FnOnce() -> Result<serde_json::Value>,
) -> Result<serde_json::Value> {
    let schema = old["schema"].as_u64();
    if !schema.is_some_and(|schema| (1..=LEGACY_SCHEMA).contains(&schema))
        || old["type_min_bytes"].as_u64() != Some(TYPE_MIN_BYTES)
    {
        return Err("sizes-refresh: unsupported source schema or type threshold".into());
    }
    let mut provenance = old["provenance"].clone();
    if matches!(schema, Some(1 | 2)) {
        let application = recorded_application(&provenance)?;
        let classes: Vec<String> = crate::instrumentation::Instrumentation::of_metadata(
            &metadata()?,
            &application.package,
            &application.features,
            application.default_features,
        )?
        .classes()
        .map(|class| class.name().to_owned())
        .collect();
        provenance["instrumentation"] = classes.into();
    }
    Ok(provenance)
}

/// The record formats a refresh reads a saved build's provenance and ELF
/// names from: the record's own, and the one before it, whose provenance
/// and memory are the same (it had no steps' times).
const SOURCE_SCHEMAS: [u64; 2] = [1, 2];

/// The provenance of the saved build in `input` in `fs` and the names of
/// the ELF files it measured: from its record ([`FILE`]) of this format,
/// else from its [`LEGACY`] summary ([`source_provenance`], `metadata`
/// supplying what an old one did not record).
fn source(
    fs: &dyn oer_tools_os_durable::FileSystem,
    input: &Path,
    metadata: impl FnOnce() -> Result<serde_json::Value>,
) -> Result<(Provenance, Vec<String>)> {
    let (provenance, elfs) = if fs.kind(&input.join(FILE))? == Some(Kind::File) {
        let old: serde_json::Value = serde_json::from_slice(&fs.read(&input.join(FILE))?)?;
        if !old["schema"]
            .as_u64()
            .is_some_and(|schema| SOURCE_SCHEMAS.contains(&schema))
            || old["memory"]["type_min_bytes"].as_u64() != Some(TYPE_MIN_BYTES)
        {
            return Err("sizes-refresh: unsupported source schema or type threshold".into());
        }
        (old["provenance"].clone(), old["memory"]["elfs"].clone())
    } else {
        let old: serde_json::Value = serde_json::from_slice(&fs.read(&input.join(LEGACY))?)?;
        (source_provenance(&old, metadata)?, old["elfs"].clone())
    };
    let names = elfs
        .as_object()
        .ok_or("sizes-refresh: missing ELF inventory")?
        .keys()
        .cloned()
        .collect();
    Ok((serde_json::from_value(provenance)?, names))
}

/// The application an older summary's `provenance` records: its package,
/// binary and features, each required.
fn recorded_application(provenance: &serde_json::Value) -> Result<crate::Application> {
    let text = |key: &str| {
        provenance[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("sizes-refresh: provenance has no {key}"))
    };
    let features = provenance["features"]
        .as_array()
        .ok_or("sizes-refresh: provenance has no features")?
        .iter()
        .map(|feature| {
            feature
                .as_str()
                .map(str::to_owned)
                .ok_or("sizes-refresh: a provenance feature is not a name")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(crate::Application {
        package: text("package")?,
        binary: text("binary")?,
        features,
        default_features: provenance["default_features"]
            .as_bool()
            .ok_or("sizes-refresh: provenance has no default_features")?,
    })
}

fn prospective_path(
    fs: &dyn oer_tools_os_durable::FileSystem,
    path: &Path,
) -> Result<std::path::PathBuf> {
    if fs.kind(path)?.is_some() {
        return Ok(fs.canonicalize(path)?);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(prospective_path(fs, parent)?.join(
        path.file_name()
            .ok_or("sizes-refresh: output has no name")?,
    ))
}

fn visit(
    parent: oer_tools_os_process::Parent,
    fs: &dyn oer_tools_os_durable::FileSystem,
    input: &Path,
    output: &Path,
    root: &Path,
) -> Result<usize> {
    let is_file = |path: &Path| -> Result<bool> { Ok(fs.kind(path)? == Some(Kind::File)) };
    if is_file(&input.join(FILE))? || is_file(&input.join(LEGACY))? {
        one(parent, fs, input, output, root)?;
        return Ok(1);
    }
    if is_file(&input.join(oer_tools_image_bundle::MANIFEST))? {
        return Err(format!(
            "sizes-refresh: missing build provenance in {}",
            input.display()
        )
        .into());
    }
    let mut names = fs.read_dir(input)?;
    names.sort();
    let mut count = 0;
    for name in names {
        let path = input.join(&name);
        if fs.symlink_metadata(&path)?.kind == Kind::Directory
            && !name.to_string_lossy().starts_with('.')
        {
            count += visit(parent, fs, &path, &output.join(&name), root)?;
        }
    }
    Ok(count)
}

fn one(
    parent: oer_tools_os_process::Parent,
    fs: &dyn oer_tools_os_durable::FileSystem,
    input: &Path,
    output: &Path,
    root: &Path,
) -> Result<()> {
    let (provenance, names) = source(fs, input, || {
        crate::manifest::workspace_metadata(parent, root)
    })?;
    for (name, hash) in &provenance.stack_policy_sources {
        if oer_tools_os_durable::sha256_file(fs, &root.join(name))? != *hash {
            return Err(format!("sizes-refresh: configuration {name} differs; --source-root must supply the original image configuration").into());
        }
    }
    let policy = oer_tools_chip_profile::policy::StackPolicy::load(
        fs,
        &root.join(&provenance.stack_policy),
    )?;
    let profile = oer_tools_chip_profile::Profile::load(fs, root, &provenance.chip)?;
    if profile.facts.rust_target != provenance.target {
        return Err("sizes-refresh: configuration target differs from original build".into());
    }
    // The runtime link's specification the saved build kept: the trap
    // entries the image installs.
    let linked = oer_tools_image_checks::linker::strict::Spec::read(
        fs,
        &input.join(oer_tools_image_checks::linker::strict::SPEC_FILE),
        &mut oer_tools_os_durable::inputs::Inputs::default(),
    )?;
    let mut elfs = BTreeMap::new();
    for name in &names {
        let (file, bootstrap) = match name.as_str() {
            "runtime" => (files::RUNTIME_ELF, false),
            "bootstrap" => (files::BOOTSTRAP_ELF, true),
            _ => return Err(format!("sizes-refresh: unsupported ELF {name}").into()),
        };
        // The facts of the saved build's links, beside its ELFs.
        let links: oer_tools_image_stack::taken::Links =
            serde_json::from_slice(&fs.read(&input.join("taken.json"))?)?;
        let stage = if bootstrap { "bootstrap" } else { "runtime" };
        elfs.insert(
            name.clone(),
            oer_tools_image_checks::sizes::remeasure(
                parent,
                oer_tools_image_checks::stack::Environment { fs },
                root,
                &profile,
                &policy,
                &input.join(file),
                oer_tools_image_checks::stack::Link {
                    stage: if bootstrap {
                        oer_chips_family_facts::generate::Stage::Bootstrap
                    } else {
                        oer_chips_family_facts::generate::Stage::Runtime
                    },
                    taken: links.fact(stage, None)?,
                    installed: if bootstrap {
                        &[]
                    } else {
                        &linked.installed_traps
                    },
                },
            )?,
        );
    }
    if elfs.is_empty() {
        return Err("sizes-refresh: no ELF measurements".into());
    }
    let mut record = Report {
        schema: oer_tools_image_report::SCHEMA,
        provenance,
        memory: Sizes {
            type_min_bytes: TYPE_MIN_BYTES,
            elfs,
            image_files: BTreeMap::new(),
            embedded_payloads: Vec::new(),
        },
        analysis: Analysis::NotAnalyzed {
            reason: "a size refresh measures a saved build's memory; it runs no check".into(),
        },
        // A refresh builds nothing: it has no build step.
        steps: Vec::new(),
    };
    super::contents(&mut record.memory, fs, input)?;
    oer_tools_os_durable::create_directories(
        fs,
        output,
        oer_tools_os_durable::jsonl::Durability::Cached,
    )?;
    crate::write_over(fs, &output.join(FILE), &record.to_bytes()?)?;
    crate::write_over(
        fs,
        &output.join(oer_tools_image_report::page::FILE),
        oer_tools_image_report::page::render(&record).as_bytes(),
    )?;
    eprintln!("sizes-refresh: {} → {}", input.display(), output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LEGACY_SCHEMA as SCHEMA, TYPE_MIN_BYTES, recorded_application, source_provenance};

    /// A summary of `schema` whose build recorded `recorded`, if anything.
    fn summary(schema: u64, recorded: Option<serde_json::Value>) -> serde_json::Value {
        let mut provenance = serde_json::json!({
            "package": "image",
            "binary": "image",
            "features": [],
            "default_features": true,
        });
        if let Some(recorded) = recorded {
            provenance["instrumentation"] = recorded;
        }
        serde_json::json!({
            "schema": schema,
            "type_min_bytes": TYPE_MIN_BYTES,
            "provenance": provenance,
        })
    }

    /// `cargo metadata` of a configuration whose `image` declares `trace`.
    fn metadata() -> crate::Result<serde_json::Value> {
        Ok(serde_json::json!({ "packages": [
            { "name": "image", "metadata": { "open-radio": { "instrumentation": ["trace"] } } },
        ] }))
    }

    #[test]
    fn a_summary_that_recorded_its_classes_keeps_them_and_an_older_one_takes_the_manifest_s() {
        for schema in [1, 2] {
            let provenance = source_provenance(&summary(schema, None), metadata).unwrap();
            assert_eq!(provenance["instrumentation"], serde_json::json!(["trace"]));
        }
        // From schema 3 the summary recorded its classes: the manifest of
        // today's configuration, which declares others, is not read.
        for schema in 3..=SCHEMA {
            let recorded = serde_json::json!(["debug-control"]);
            let provenance = source_provenance(&summary(schema, Some(recorded.clone())), || {
                panic!("schema {schema}: the manifest is read")
            })
            .unwrap();
            assert_eq!(provenance["instrumentation"], recorded, "schema {schema}");
        }
    }

    #[test]
    fn a_schema_outside_one_to_today_s_or_another_threshold_is_refused() {
        for schema in [0, SCHEMA + 1] {
            let error = source_provenance(&summary(schema, None), metadata)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("unsupported source schema"),
                "{schema}: {error}"
            );
        }
        let mut other = summary(SCHEMA, Some(serde_json::json!([])));
        other["type_min_bytes"] = serde_json::json!(TYPE_MIN_BYTES + 1);
        assert!(source_provenance(&other, metadata).is_err());
    }

    #[test]
    fn an_older_summary_names_its_application_or_its_refresh_fails() {
        let mut provenance = serde_json::json!({
            "package": "image",
            "binary": "image",
            "features": ["oer/esp32s31"],
            "default_features": false,
        });
        let application = recorded_application(&provenance).unwrap();
        assert_eq!(application.package, "image");
        assert_eq!(application.features, ["oer/esp32s31"]);
        assert!(!application.default_features);
        // No value stands in for a missing one.
        provenance
            .as_object_mut()
            .unwrap()
            .remove("default_features");
        let error = recorded_application(&provenance).unwrap_err().to_string();
        assert!(error.contains("no default_features"), "{error}");
    }
}
