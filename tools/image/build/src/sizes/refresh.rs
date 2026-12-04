//! Reanalyse saved ELF bundles; input directories remain read-only.
use super::{FILE, Provenance, SCHEMA, Summary};
use crate::Result;
use oer_tools_image_bundle::files;
use oer_tools_image_checks::sizes::{Measurements, TYPE_MIN_BYTES};
use oer_tools_os_durable::Kind;
use std::{collections::BTreeMap, path::Path};

/// Regenerate summaries in a separate output tree, retaining original build
/// provenance. `root` supplies the original image configuration, not binaries.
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
        return Err(format!("no sizes.json in {}", input.display()).into());
    }
    Ok(count)
}

/// Write `bytes` as the file `path` in `fs`, a plain write as
/// `std::fs::write` makes: a new file, or the one already there emptied and
/// written.
fn write(fs: &dyn oer_tools_os_durable::FileSystem, path: &Path, bytes: &[u8]) -> Result<()> {
    let named = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut file = match fs.open_append(path, oer_tools_os_durable::Creation::New) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut file = fs
                .open_append(path, oer_tools_os_durable::Creation::Existing)
                .map_err(named)?;
            file.set_len(0).map_err(named)?;
            file
        }
        Err(error) => return Err(named(error).into()),
    };
    Ok(file.write_all(bytes).map_err(named)?)
}

/// The instrumentation classes of the build `provenance` (a summary of
/// schema 1 or 2, which did not record them) describes: what `root`'s
/// manifest declares for its package and features, `root` being the
/// original configuration the refresh is given.
fn recorded_classes(
    parent: oer_tools_os_process::Parent,
    provenance: &serde_json::Value,
    root: &Path,
) -> Result<Vec<String>> {
    let application = recorded_application(provenance)?;
    Ok(
        crate::instrumentation::Instrumentation::declared(parent, root, &application)?
            .classes()
            .map(|class| class.name().to_owned())
            .collect(),
    )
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
    if is_file(&input.join(FILE))? {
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
    let old: serde_json::Value = serde_json::from_slice(&fs.read(&input.join(FILE))?)?;
    let schema = old["schema"].as_u64();
    if !matches!(schema, Some(1..=3)) || old["type_min_bytes"].as_u64() != Some(TYPE_MIN_BYTES) {
        return Err("sizes-refresh: unsupported source schema or type threshold".into());
    }
    let mut provenance = old["provenance"].clone();
    if schema != Some(SCHEMA.into()) {
        provenance["instrumentation"] = recorded_classes(parent, &provenance, root)?.into();
    }
    let provenance: Provenance = serde_json::from_value(provenance)?;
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
    let mut elfs = BTreeMap::new();
    for name in old["elfs"]
        .as_object()
        .ok_or("sizes-refresh: missing ELF inventory")?
        .keys()
    {
        let (file, bootstrap) = match name.as_str() {
            "runtime" => (files::RUNTIME_ELF, false),
            "bootstrap" => (files::BOOTSTRAP_ELF, true),
            _ => return Err(format!("sizes-refresh: unsupported ELF {name}").into()),
        };
        elfs.insert(
            name.clone(),
            Measurements::remeasure(
                parent,
                oer_tools_image_checks::stack::Environment {
                    clock: &(std::rc::Rc::new(oer_tools_os_clock::HostClock::new())
                        as std::rc::Rc<dyn oer_portable_clock::Clock>),
                    fs,
                },
                root,
                &profile,
                &policy,
                &input.join(file),
                bootstrap,
            )?,
        );
    }
    if elfs.is_empty() {
        return Err("sizes-refresh: no ELF measurements".into());
    }
    let mut summary = Summary {
        schema: SCHEMA,
        type_min_bytes: TYPE_MIN_BYTES,
        provenance,
        elfs,
        image_files: BTreeMap::new(),
        embedded_payloads: Vec::new(),
    };
    summary.contents(fs, input)?;
    oer_tools_os_durable::create_directories(
        fs,
        output,
        oer_tools_os_durable::jsonl::Durability::Cached,
    )?;
    let mut bytes = serde_json::to_vec_pretty(&summary)?;
    bytes.push(b'\n');
    write(fs, &output.join(FILE), &bytes)?;
    eprintln!("sizes-refresh: {} → {}", input.display(), output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::recorded_application;
    use oer_tools_os_durable::{FileSystem as _, Memory};
    use std::path::Path;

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

    #[test]
    fn a_summary_written_again_replaces_the_last_one_and_a_new_one_is_created() {
        let fs = Memory::default();
        let path = Path::new("/sizes/summary.json");
        fs.put(path, b"the last refresh's summary, longer").unwrap();
        super::write(&fs, path, b"this one").unwrap();
        assert_eq!(fs.read(path).unwrap(), b"this one");
        let new = Path::new("/sizes/new.json");
        super::write(&fs, new, b"first").unwrap();
        assert_eq!(fs.read(new).unwrap(), b"first");
        // A directory under the name is refused and kept.
        fs.put(Path::new("/sizes/held/inner"), b"").unwrap();
        assert!(super::write(&fs, Path::new("/sizes/held"), b"x").is_err());
        assert_eq!(fs.read(Path::new("/sizes/held/inner")).unwrap(), b"");
    }
}
