//! Remeasure saved ELF bundles; input directories remain read-only.
use super::FILE;
use crate::Result;
use oer_build_image_bundle::files;
use oer_build_image_report::memory::TYPE_MIN_BYTES;
use oer_build_image_report::{Analysis, Provenance, Report, Sizes};
use oer_os_files::Kind;
use std::{collections::BTreeMap, path::Path};

/// Write records of the memory of saved builds in a separate output tree,
/// retaining their original provenance: a record whose analysis is not run
/// again. `root` supplies the original image configuration, not binaries.
/// Every tree is in `fs`.
pub fn refresh(
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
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
        return Err(format!("no {FILE} in {}", input.display()).into());
    }
    Ok(count)
}

/// What a refresh takes of a saved build's record: where the build came from
/// and which ELF files it measured. The rest is measured again.
#[derive(serde::Deserialize)]
struct Saved {
    provenance: Provenance,
    memory: Measured,
}

#[derive(serde::Deserialize)]
struct Measured {
    elfs: BTreeMap<String, serde::de::IgnoredAny>,
}

/// The provenance of the build saved in `input` of `fs`, and the names of the
/// ELF files that its record ([`FILE`]) measured.
pub(super) fn source(
    fs: &dyn oer_os_files::FileSystem,
    input: &Path,
) -> Result<(Provenance, Vec<String>)> {
    let path = input.join(FILE);
    let saved: Saved = serde_json::from_slice(&fs.read(&path)?)
        .map_err(|error| format!("sizes-refresh: {}: {error}", path.display()))?;
    Ok((saved.provenance, saved.memory.elfs.into_keys().collect()))
}

fn prospective_path(fs: &dyn oer_os_files::FileSystem, path: &Path) -> Result<std::path::PathBuf> {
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
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
    input: &Path,
    output: &Path,
    root: &Path,
) -> Result<usize> {
    let is_file = |path: &Path| -> Result<bool> { Ok(fs.kind(path)? == Some(Kind::File)) };
    if is_file(&input.join(FILE))? {
        one(parent, fs, input, output, root)?;
        return Ok(1);
    }
    if is_file(&input.join(oer_build_image_bundle::MANIFEST))? {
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
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
    input: &Path,
    output: &Path,
    root: &Path,
) -> Result<()> {
    let (provenance, names) = source(fs, input)?;
    for (name, hash) in &provenance.stack_policy_sources {
        if oer_os_files::sha256_file(fs, &root.join(name))? != *hash {
            return Err(format!("sizes-refresh: configuration {name} differs; --source-root must supply the original image configuration").into());
        }
    }
    let policy = oer_build_chip_profile::policy::StackPolicy::load(
        fs,
        &root.join(&provenance.stack_policy),
    )?;
    let profile = oer_build_chip_profile::Profile::load(fs, root, &provenance.chip)?;
    if profile.facts.rust_target != provenance.target {
        return Err("sizes-refresh: configuration target differs from original build".into());
    }
    // The runtime link's specification the saved build kept: the trap
    // entries the image installs.
    let linked = oer_build_image_checks::linker::strict::Spec::read(
        fs,
        &input.join(oer_build_image_checks::linker::strict::SPEC_FILE),
        &mut oer_os_files::inputs::Inputs::default(),
    )?;
    let mut elfs = BTreeMap::new();
    for name in &names {
        let (file, bootstrap) = match name.as_str() {
            "runtime" => (files::RUNTIME_ELF, false),
            "bootstrap" => (files::BOOTSTRAP_ELF, true),
            _ => return Err(format!("sizes-refresh: unsupported ELF {name}").into()),
        };
        // The facts of the saved build's links, beside its ELFs.
        let links: oer_build_image_stack::taken::Links =
            serde_json::from_slice(&fs.read(&input.join("taken.json"))?)?;
        let stage = if bootstrap { "bootstrap" } else { "runtime" };
        elfs.insert(
            name.clone(),
            oer_build_image_checks::sizes::remeasure(
                parent,
                oer_build_image_checks::stack::Environment { fs },
                root,
                &profile,
                &policy,
                &input.join(file),
                (
                    oer_build_image_checks::stack::Link {
                        stage: if bootstrap {
                            oer_build_chip_facts::roots::Stage::Bootstrap
                        } else {
                            oer_build_chip_facts::roots::Stage::Runtime
                        },
                        taken: links.fact(stage, None)?,
                        installed: if bootstrap {
                            &[]
                        } else {
                            &linked.installed_traps
                        },
                    },
                    &linked.stack_reviews,
                ),
            )?,
        );
    }
    if elfs.is_empty() {
        return Err("sizes-refresh: no ELF measurements".into());
    }
    let mut record = Report {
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
    oer_os_files::create_directories(fs, output, oer_os_files::jsonl::Durability::Cached)?;
    crate::write_over(fs, &output.join(FILE), &record.to_bytes()?)?;
    crate::write_over(
        fs,
        &output.join(oer_build_image_report::page::FILE),
        oer_build_image_report::page::render(&record).as_bytes(),
    )?;
    eprintln!("sizes-refresh: {} → {}", input.display(), output.display());
    Ok(())
}
