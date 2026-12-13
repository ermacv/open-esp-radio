//! The image's record ([`oer_tools_image_report::Report`]): its provenance
//! and memory, which the build begins and measures, and the size
//! comparisons under the owner's rule #375.
use crate::{ImageSpec, Result};
use oer_tools_os_process::{Parent, Program};
use std::{collections::BTreeMap, path::Path};

pub mod compare;
mod refresh;
pub use compare::{Comparison, Verdict, compare_composition, compare_directories};
pub use refresh::refresh;

pub use oer_tools_image_report::FILE;
use oer_tools_image_report::{Analysis, Analyzed, EmbeddedPayload, Provenance, Report, Sizes};

/// The record a build of `spec` begins: its provenance, no memory yet and
/// no gate.
pub(crate) fn record(
    parent: Parent,
    spec: &ImageSpec,
    profile: &oer_tools_chip_profile::Profile,
    instrumentation: &crate::instrumentation::Instrumentation,
) -> Result<Building> {
    let mut git = Program::new("git");
    git.current_dir(&spec.root).args(["rev-parse", "HEAD"]);
    let commit = capture(parent, &mut git)?;
    let dirty = !capture(
        parent,
        Program::new("git").current_dir(&spec.root).args([
            "status",
            "--porcelain",
            "--untracked-files=normal",
        ]),
    )?
    .is_empty();
    let rustc = capture(
        parent,
        oer_tools_repository_toolchain::command(
            parent,
            oer_tools_repository_toolchain::Tool::Rustc,
        )?
        .current_dir(&spec.root)
        .arg("-vV"),
    )?;
    let mut configuration_sha256: BTreeMap<String, Option<String>> = spec
        .runtime_environment
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                value
                    .as_ref()
                    .map(|v| oer_tools_os_durable::sha256_bytes(v.as_bytes())),
            )
        })
        .collect();
    // Cargo's [env] defaults and ambient compiler configuration are part
    // of the image too. Keep values private, including those set by a
    // caller instead of by the runtime recipe.
    let config: toml::Table = toml::from_str(&std::fs::read_to_string(
        spec.root.join(".cargo/config.toml"),
    )?)?;
    let mut forced = BTreeMap::new();
    if let Some(defaults) = config.get("env").and_then(toml::Value::as_table) {
        for (name, setting) in defaults
            .iter()
            .filter(|(name, _)| image_configuration(name))
        {
            let value = setting
                .as_str()
                .or_else(|| setting.get("value").and_then(toml::Value::as_str))
                .ok_or("invalid image environment setting")?;
            let digest = Some(oer_tools_os_durable::sha256_bytes(value.as_bytes()));
            configuration_sha256.insert(name.clone(), digest.clone());
            if setting.get("force").and_then(toml::Value::as_bool) == Some(true) {
                forced.insert(name.clone(), digest);
            }
        }
    }
    for (name, value) in std::env::vars_os() {
        if let Some(name) = name.to_str().filter(|name| image_configuration(name)) {
            configuration_sha256.insert(
                name.into(),
                Some(oer_tools_os_durable::sha256_bytes(value.as_encoded_bytes())),
            );
        }
    }
    configuration_sha256.extend(forced);
    let policy_path = spec.root.join(&spec.stack_policy);
    let source = std::fs::read_to_string(&policy_path)?;
    let policy: toml::Table = toml::from_str(&source)?;
    let mut stack_policy_sources = BTreeMap::from([(
        spec.stack_policy.to_string_lossy().into_owned(),
        oer_tools_os_durable::sha256_bytes(source.as_bytes()),
    )]);
    if let Some(base) = policy.get("extends").and_then(toml::Value::as_str) {
        let path = policy_path
            .parent()
            .ok_or("policy has no parent")?
            .join(base);
        let relative = path.strip_prefix(&spec.root)?;
        stack_policy_sources.insert(
            relative.to_string_lossy().into_owned(),
            oer_tools_os_durable::sha256_file(&oer_tools_os_durable::Host, &path)?,
        );
    }
    let manifest: toml::Table =
        toml::from_str(&std::fs::read_to_string(spec.root.join("Cargo.toml"))?)?;
    let profiles = manifest.get("profile").ok_or("missing Cargo profiles")?;
    let level = spec.level.profile();
    let profile_settings = profile_settings(profiles, level)?;
    let mut features = spec.application.features.clone();
    features.sort();
    features.dedup();
    Ok(record_of(Provenance {
        commit,
        dirty,
        rustc,
        chip: spec.chip.clone(),
        package: spec.application.package.clone(),
        binary: spec.application.binary.clone(),
        target: profile.facts.rust_target.clone(),
        profile: level.into(),
        profile_settings,
        features,
        default_features: spec.application.default_features,
        instrumentation: instrumentation
            .classes()
            .map(|class| class.name().to_owned())
            .collect(),
        purpose: spec.purpose,
        layout_seed: spec.layout_seed.map(u32::from),
        configuration_sha256,
        stack_policy: spec.stack_policy.to_string_lossy().into_owned(),
        stack_policy_sources,
        flags: BTreeMap::new(),
    }))
}

/// The record a build with `provenance` begins: no memory yet and no gate.
pub(crate) fn record_of(provenance: Provenance) -> Building {
    Building {
        provenance,
        memory: Sizes {
            type_min_bytes: oer_tools_image_report::memory::TYPE_MIN_BYTES,
            elfs: BTreeMap::new(),
            image_files: BTreeMap::new(),
            embedded_payloads: Vec::new(),
        },
        analyzed: Analyzed::default(),
        steps: Vec::new(),
    }
}

/// The record a build fills: its provenance, each ELF's memory as the
/// checks measure it, and what the checks found. It becomes the image's
/// [`Report`] when it is published.
#[derive(Clone, Debug)]
pub(crate) struct Building {
    pub(crate) provenance: Provenance,
    pub(crate) memory: Sizes,
    pub(crate) analyzed: Analyzed,
    /// The time each step took, in the order they ended.
    pub(crate) steps: Vec<oer_tools_image_report::steps::Step>,
}

/// Record in `record` the compiler flags `command` built `elf` with, the
/// checkout `root` normalized.
pub(crate) fn flags(
    record: &mut Building,
    elf: &str,
    command: &Program,
    root: &Path,
) -> Result<()> {
    let mut flags = BTreeMap::new();
    for name in ["CARGO_ENCODED_RUSTFLAGS", "CFLAGS", "CXXFLAGS", "CC", "CXX"] {
        if let Some(value) = std::env::var_os(name) {
            flags.insert(
                name.into(),
                value
                    .to_str()
                    .ok_or("non-UTF-8 compiler flags")?
                    .replace(root.to_str().ok_or("non-UTF-8 checkout path")?, "$ROOT"),
            );
        }
    }
    for (key, value) in command.get_envs() {
        let key = key.to_str().ok_or("non-UTF-8 compiler environment name")?;
        if (key.contains("FLAGS") || key.starts_with("OPEN_RADIO_"))
            && let Some(value) = value
        {
            flags.insert(
                key.into(),
                value
                    .to_str()
                    .ok_or("non-UTF-8 compiler flags")?
                    .replace(root.to_str().ok_or("non-UTF-8 checkout path")?, "$ROOT"),
            );
        }
    }
    record.provenance.flags.insert(elf.into(), flags);
    Ok(())
}

/// Write `record` into `output` in `fs`, the image files there measured;
/// the record as written.
pub(crate) fn publish(
    record: &Building,
    fs: &dyn oer_tools_os_durable::FileSystem,
    output: &Path,
) -> Result<Report> {
    let mut measured = Report {
        schema: oer_tools_image_report::SCHEMA,
        provenance: record.provenance.clone(),
        memory: record.memory.clone(),
        analysis: Analysis::Analyzed(record.analyzed.clone()),
        steps: record.steps.clone(),
    };
    contents(&mut measured.memory, fs, output)?;
    crate::write_over(fs, &output.join(FILE), &measured.to_bytes()?)?;
    crate::write_over(
        fs,
        &output.join(oer_tools_image_report::page::FILE),
        oer_tools_image_report::page::render(&measured).as_bytes(),
    )?;
    Ok(measured)
}

/// Measure into `sizes` the image files of `directory` in `fs` and the
/// runtime copy its bootstrap embeds.
pub(crate) fn contents(
    sizes: &mut Sizes,
    fs: &dyn oer_tools_os_durable::FileSystem,
    directory: &Path,
) -> Result<()> {
    use oer_tools_image_bundle::files;
    use oer_tools_os_durable::Kind;
    sizes.image_files.clear();
    sizes.embedded_payloads.clear();
    let is_file = |path: &Path| -> Result<bool> { Ok(fs.kind(path)? == Some(Kind::File)) };
    for name in [files::RUNTIME_BIN, files::APPLICATION] {
        let path = directory.join(name);
        if is_file(&path)? {
            sizes
                .image_files
                .insert(name.into(), fs.metadata(&path)?.len);
        }
    }
    let bootstrap = directory.join(files::BOOTSTRAP_ELF);
    let runtime = directory.join(files::RUNTIME_BIN);
    if !is_file(&bootstrap)? || !is_file(&runtime)? {
        return Ok(());
    }
    let payload = fs.read(&runtime)?;
    if payload.is_empty() {
        return Err("sizes: embedded runtime payload is empty".into());
    }
    let data = fs.read(&bootstrap)?;
    let elf = oer_tools_analysis_elf::Executable::read(&data)?;
    for section in elf
        .sections()
        .filter(|s| s.allocated && !s.writable && !s.nobits)
    {
        for (offset, _) in section
            .data
            .windows(payload.len())
            .enumerate()
            .filter(|(_, bytes)| *bytes == payload.as_slice())
        {
            sizes.embedded_payloads.push(EmbeddedPayload {
                source_file: files::RUNTIME_BIN.into(),
                elf: "bootstrap".into(),
                section: section.name.into(),
                address: section.address + offset as u64,
                bytes: payload.len() as u64,
                sha256: oer_tools_os_durable::sha256_bytes(&payload),
            });
        }
    }
    if sizes.embedded_payloads.is_empty() {
        return Err("sizes: bootstrap contains no byte-identical copy of runtime.bin".into());
    }
    if sizes.embedded_payloads.len() != 1 {
        return Err("sizes: bootstrap runtime copy is ambiguous".into());
    }
    Ok(())
}

fn image_configuration(name: &str) -> bool {
    name.starts_with("ESP_HAL_CONFIG_") || name.starts_with("CARGO_PROFILE_")
}

fn capture(parent: Parent, command: &mut Program) -> Result<String> {
    let output = crate::output(parent, command)?;
    if !output.status.success() {
        return Err(format!(
            "size provenance command failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().into())
}

/// The settings of the Cargo profile `name` of `profiles` (the root
/// manifest's `[profile]`), then of each profile it inherits, by name.
fn profile_settings(profiles: &toml::Value, name: &str) -> Result<String> {
    let profile = profiles
        .get(name)
        .ok_or_else(|| format!("missing profile `{name}`"))?;
    let mut settings = profile.to_string();
    let mut inherited = profile;
    while let Some(parent) = inherited.get("inherits").and_then(toml::Value::as_str) {
        inherited = profiles
            .get(parent)
            .ok_or_else(|| format!("missing parent profile `{parent}`"))?;
        settings.push_str(&format!("\n{parent}: {inherited}"));
    }
    Ok(settings)
}

#[cfg(test)]
mod level_tests {
    use super::*;

    #[test]
    fn a_levels_settings_name_every_profile_it_inherits() {
        let profiles: toml::Value = toml::from_str(
            "[firmware]\ninherits = \"release\"\nopt-level = \"s\"\n\
             [firmware-speed]\ninherits = \"firmware\"\nopt-level = 3\n\
             [release]\nlto = \"fat\"\n",
        )
        .unwrap();
        let speed = profile_settings(&profiles, crate::Level::Speed.profile()).unwrap();
        let lines: Vec<&str> = speed.lines().collect();
        assert!(lines[0].contains("opt-level = 3"), "{speed}");
        assert!(
            lines.iter().any(|line| line.starts_with("firmware: ")),
            "{speed}"
        );
        assert!(
            lines.iter().any(|line| line.starts_with("release: ")),
            "{speed}"
        );
        let size = profile_settings(&profiles, crate::Level::Size.profile()).unwrap();
        assert!(size.contains("opt-level = \"s\""), "{size}");
        assert!(!size.contains("firmware: "), "{size}");
        assert!(profile_settings(&profiles, "absent").is_err());
    }
}
