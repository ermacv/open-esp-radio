//! Compiler value reports, selected by Cargo artifacts rather than cache age.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    time::SystemTime,
};

use oer_host_os_process::{Parent, Program};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Result, build_log::BuildLog};

const BINARY: &str = "oer-build-image-compiler-facts";
const SUFFIX: &str = ".large-values.json";

/// Which file of the host a path names: two paths with one identity are
/// links of one file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    device: u64,
    inode: u64,
}

/// What the collector reads of Cargo's caches, and the one change it makes
/// there; its decisions are functions of what this answers.
trait Cache {
    /// Which file `path` names.
    fn identity(&self, path: &Path) -> Result<Identity>;
    /// When the file `path` was last written.
    fn modified(&self, path: &Path) -> Result<SystemTime>;
    /// The SHA-256 of the file `path`.
    fn digest(&self, path: &Path) -> Result<String>;
    /// The bytes of the file `path`.
    fn read(&self, path: &Path) -> Result<Vec<u8>>;
    /// The paths of the entries of the directory `directory`.
    fn entries(&self, directory: &Path) -> Result<Vec<PathBuf>>;
    /// `path` with every link resolved.
    fn canonical(&self, path: &Path) -> Result<PathBuf>;
    /// Remove the directory `path` and everything below it.
    fn remove_directory(&self, path: &Path) -> Result<()>;
}

/// The host's Cargo caches: each answer is a thin line to the host's file
/// system, held by no test (the decisions are tested on a view of values).
struct HostCache;

impl Cache for HostCache {
    fn identity(&self, path: &Path) -> Result<Identity> {
        let metadata = fs::metadata(path)?;
        Ok(Identity {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn modified(&self, path: &Path) -> Result<SystemTime> {
        Ok(fs::metadata(path)?.modified()?)
    }

    fn digest(&self, path: &Path) -> Result<String> {
        oer_host_os_files::sha256_file(&oer_host_os_files::Host, path)
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>> {
        Ok(fs::read(path)?)
    }

    fn entries(&self, directory: &Path) -> Result<Vec<PathBuf>> {
        Ok(fs::read_dir(directory)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<_>>()?)
    }

    fn canonical(&self, path: &Path) -> Result<PathBuf> {
        Ok(path.canonicalize()?)
    }

    fn remove_directory(&self, path: &Path) -> Result<()> {
        Ok(fs::remove_dir_all(path)?)
    }
}

#[derive(Clone, Deserialize)]
struct Package {
    id: String,
    name: String,
    manifest_path: PathBuf,
}

struct Workspace {
    packages: Vec<Package>,
    build_directory: PathBuf,
}

/// `cargo`'s `metadata` of the workspace at `root` with the target
/// directory `cache`, given as the build that wrote it gives it: by
/// `CARGO_TARGET_DIR`, which an inherited value of the same variable would
/// otherwise override (Cargo ranks it above any configuration).
fn metadata_command(mut cargo: Program, root: &Path, cache: &Path) -> Program {
    cargo
        .current_dir(root)
        .args(["metadata", "--format-version=1", "--no-deps", "--locked"])
        .env("CARGO_TARGET_DIR", cache);
    cargo
}

/// What `cargo metadata` prints for the workspace at `root` with the target
/// directory `cache`: a thin line, held by no test (what it prints is
/// tested as data by [`workspace`]).
fn metadata(parent: Parent, root: &Path, cache: &Path) -> Result<Vec<u8>> {
    let output = crate::output(
        parent,
        &mut metadata_command(crate::cargo::command(parent), root, cache),
    )?;
    if !output.status.success() {
        return Err(format!(
            "large-values workspace metadata: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(output.stdout)
}

/// The workspace `cargo metadata` printed as `stdout`: its members alone,
/// each manifest by its canonical path in `cache`'s view, and the build
/// directory.
fn workspace(cache: &impl Cache, stdout: &[u8]) -> Result<Workspace> {
    #[derive(Deserialize)]
    struct Metadata {
        packages: Vec<Package>,
        workspace_members: BTreeSet<String>,
        build_directory: PathBuf,
    }
    let metadata: Metadata = serde_json::from_slice(stdout)?;
    let packages = metadata
        .packages
        .into_iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .map(|mut package| {
            package.manifest_path = cache.canonical(&package.manifest_path)?;
            Ok(package)
        })
        .collect::<Result<_>>()?;
    Ok(Workspace {
        packages,
        build_directory: metadata.build_directory,
    })
}

/// Install the reporter without changing Cargo's artifact namespace or rustc
/// arguments: the driver's identity, which the caller gives Cargo as a
/// target rustflag ([`oer_build_image_taken::driver_flag`]).
pub(crate) fn configure(
    parent: Parent,
    command: &mut Program,
    root: &Path,
    target: &Path,
    rust_target: &str,
    limit: u64,
) -> Result<String> {
    let binary = crate::compiler::build_host_tool(parent, root, target, BINARY, BINARY)?;
    let identity = oer_host_os_files::sha256_file(&oer_host_os_files::Host, &binary)?;
    let manifests: Vec<_> = workspace(&HostCache, &metadata(parent, root, target)?)?
        .packages
        .into_iter()
        .map(|package| package.manifest_path)
        .collect();
    command
        .env("RUSTC_WRAPPER", &binary)
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env(
            "OER_LARGE_VALUES_WORKSPACE",
            serde_json::to_string(&manifests)?,
        )
        .env("OER_LARGE_VALUES_TARGET", rust_target)
        .env("OER_LARGE_VALUES_LIMIT", limit.to_string())
        .env("OER_LARGE_VALUES_DRIVER_ID", &identity);
    Ok(identity)
}

#[derive(Deserialize)]
struct Artifact {
    reason: String,
    #[serde(default)]
    package_id: String,
    #[serde(default)]
    manifest_path: PathBuf,
    #[serde(default)]
    target: Target,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default)]
    filenames: Vec<PathBuf>,
    executable: Option<PathBuf>,
}

#[derive(Default, Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

#[derive(Serialize)]
struct Coverage {
    stage: String,
    package_id: String,
    target: String,
    features: Vec<String>,
    status: String,
    /// The compiler's facts. Additional fact collections can be added
    /// by the compiler tool without changing the image envelope.
    facts: Option<Value>,
    error: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct Report {
    max_move_bytes: u64,
    crates: Vec<Coverage>,
    /// Every link the build made, with its taken fact, which
    /// [`Report::publish_taken`] writes as the image's.
    #[serde(skip)]
    taken: Vec<oer_build_image_stack::taken::Link>,
}

impl Report {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            max_move_bytes: limit,
            crates: Vec::new(),
            taken: Vec::new(),
        }
    }

    pub(crate) fn append(&mut self, other: Self) {
        self.crates.extend(other.crates);
        self.taken.extend(other.taken);
    }

    /// The taken fact of the link of `stage` whose binary is `binary`, or
    /// of the stage's one link.
    pub(crate) fn taken(
        &self,
        stage: &str,
        binary: Option<&str>,
    ) -> Result<&oer_build_image_stack::taken::Fact> {
        oer_build_image_stack::taken::find(&self.taken, stage, binary)
    }

    /// Write the image's taken-address fact (`taken.json`) into `output`.
    pub(crate) fn publish_taken(&self, output: &Path) -> Result<()> {
        crate::taken::publish(&self.taken, output)
    }

    pub(crate) fn publish(&mut self, output: &Path) -> Result<()> {
        let (json, text) = self.rendered()?;
        fs::write(output.join("large-values.json"), json)?;
        fs::write(output.join("large-values.txt"), text)?;
        Ok(())
    }

    /// The report's JSON and text, in the order of its units.
    fn rendered(&mut self) -> Result<(Vec<u8>, String)> {
        use std::fmt::Write as _;
        self.sort();
        let mut text = format!(
            "MIR values > {} bytes (before LLVM; not final stack frames)\n",
            self.max_move_bytes
        );
        for coverage in &self.crates {
            writeln!(
                text,
                "\n{} {} {} {:?}: {}",
                coverage.stage,
                coverage.package_id,
                coverage.target,
                coverage.features,
                coverage.status
            )?;
            if let Some(error) = &coverage.error {
                writeln!(text, "  {error}")?;
            }
            if let Some(facts) = &coverage.facts {
                writeln!(
                    text,
                    "  {} instances; {} with signature inspection only (no exported MIR body)",
                    facts["instances"],
                    facts["bodies_unavailable"].as_array().map_or(0, Vec::len)
                )?;
                if let Some(errors) = facts["errors"].as_array() {
                    for error in errors {
                        writeln!(text, "  inspection error: {error}")?;
                    }
                }
                if let Some(records) = facts["records"].as_array() {
                    for record in records {
                        writeln!(
                            text,
                            "  {} B {} {} in {}\n    {}\n    {}",
                            record["bytes"],
                            record["role"].as_str().unwrap_or_default(),
                            record["place"].as_str().unwrap_or_default(),
                            record["instance"].as_str().unwrap_or_default(),
                            record["ty"].as_str().unwrap_or_default(),
                            record["span"].as_str().unwrap_or_default()
                        )?;
                    }
                }
            }
        }
        Ok((serde_json::to_vec_pretty(self)?, text))
    }

    /// Every unit in one order, whatever order Cargo reported them in: a
    /// package built both for the target and for the host (a build
    /// script's dependency) is told apart by its status, and any other
    /// pair by its error and its facts.
    fn sort(&mut self) {
        let key = |coverage: &Coverage| {
            (
                coverage.stage.clone(),
                coverage.package_id.clone(),
                coverage.target.clone(),
                coverage.features.clone(),
                coverage.status.clone(),
                coverage.error.clone(),
                coverage.facts.as_ref().map(ToString::to_string),
            )
        };
        self.crates.sort_by_cached_key(key);
    }
}

/// The package name of a Cargo package id: `…#name@version`, or `…/name#version`.
fn package_name(id: &str) -> Option<&str> {
    let (source, spec) = id.rsplit_once('#')?;
    match spec.split_once('@') {
        Some((name, _)) => Some(name),
        None => source.rsplit('/').next(),
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct Collector {
    packages: BTreeMap<String, Package>,
    release: PathBuf,
    intermediates: PathBuf,
    driver_id: String,
    limit: u64,
}

/// The collector's cache as the files the taken assembler reads.
struct Files<'a, C>(&'a C);

impl<C: Cache> oer_build_image_stack::taken::Files for Files<'_, C> {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        self.0.read(path).map_err(std::io::Error::other)
    }
}

impl Collector {
    fn new(
        parent: Parent,
        &CargoBuild {
            root,
            cache,
            target,
            profile,
        }: &CargoBuild<'_>,
        command: &Program,
    ) -> Result<Self> {
        let environment = |name: &str| {
            command.get_envs().find_map(|(key, value)| {
                (key == name)
                    .then_some(value)
                    .flatten()
                    .map(|value| value.to_string_lossy().into_owned())
            })
        };
        let workspace = workspace(&HostCache, &metadata(parent, root, cache)?)?;
        Ok(Self {
            packages: workspace
                .packages
                .into_iter()
                .map(|package| (package.id.clone(), package))
                .collect(),
            release: cache.join(target).join(profile),
            intermediates: workspace.build_directory.join(target).join(profile),
            driver_id: environment("OER_LARGE_VALUES_DRIVER_ID")
                .ok_or("no compiler reporter identity")?,
            limit: environment("OER_LARGE_VALUES_LIMIT")
                .ok_or("no compiler value limit")?
                .parse()?,
        })
    }

    fn validate(&self, cache: &impl Cache, path: &Path, manifest: &Path) -> Result<Value> {
        let report: Value = serde_json::from_slice(&cache.read(path)?)?;
        if report["driver_id"] != self.driver_id
            || report["max_move_bytes"] != self.limit
            || report["manifest"] != manifest.to_string_lossy().as_ref()
            || !report["records"].is_array()
            || !report["metadata_hash"].is_string()
        {
            return Err(format!("stale or invalid compiler facts: {}", path.display()).into());
        }
        Ok(report)
    }

    /// Where Cargo keeps the units of the package of `artifact`: a directory
    /// a unit, named by its hash, whose outputs lie in its `out`.
    fn units(&self, artifact: &Artifact) -> Result<PathBuf> {
        let name = self
            .name(&artifact.package_id)
            .ok_or("a Cargo package id without a name")?;
        Ok(self.unit_directories(name))
    }

    /// The units' directory of the package `name`.
    fn unit_directories(&self, name: &str) -> PathBuf {
        self.intermediates.join("build").join(name)
    }

    /// The name of the package `id`: a workspace package's by the
    /// workspace's metadata, a dependency's by its id.
    fn name<'a>(&'a self, id: &'a str) -> Option<&'a str> {
        self.packages
            .get(id)
            .map(|package| package.name.as_str())
            .or_else(|| package_name(id))
    }

    fn artifact(&self, cache: &impl Cache, artifact: &Artifact) -> Result<PathBuf> {
        let units = self.units(artifact)?;
        let selected = if let Some(binary) = &artifact.executable {
            binary
        } else {
            artifact
                .filenames
                .iter()
                .find(|path| {
                    path.extension().is_some_and(|extension| {
                        extension == "rlib" || extension == "rmeta" || extension == "a"
                    })
                })
                .ok_or("no library artifact")?
        };
        if selected.starts_with(&units) {
            return Ok(selected.clone());
        }
        // Cargo uplifts both executables and primary rlib/staticlib outputs
        // without a hash. File identity selects their exact unit, including
        // feature variants with identical contents.
        let selected_identity = cache.identity(selected)?;
        let name = artifact.target.name.replace('-', "_");
        let mut copies = Vec::new();
        let selected_digest = cache.digest(selected)?;
        for unit in cache.entries(&units)? {
            let Some(hash) = unit
                .file_name()
                .and_then(|hash| hash.to_str())
                .filter(|hash| valid_hash(hash))
            else {
                continue;
            };
            // A library's file carries its unit's hash, a binary's does not.
            let wanted = if artifact.executable.is_some() {
                name.clone()
            } else {
                format!("lib{name}-{hash}")
            };
            for path in cache.entries(&unit.join("out"))? {
                if path.extension() != selected.extension()
                    || path.file_stem().is_none_or(|stem| stem != wanted.as_str())
                {
                    continue;
                }
                if cache.identity(&path)? == selected_identity {
                    return Ok(path);
                }
                if cache.digest(&path)? == selected_digest {
                    copies.push(path);
                }
            }
        }
        // Cargo copies uplifts across filesystems. Content proves the copied
        // unit only when it is unique. Among byte-identical units, this
        // build's is the one its driver compiled: a unit of an earlier
        // driver stays beside it with its own hash and the same bytes.
        if copies.len() > 1 {
            copies.retain(|path| self.compiled_by_this_driver(cache, path, artifact));
        }
        match copies.as_slice() {
            [path] => Ok(path.clone()),
            [] => Err(format!("no Cargo unit made {}", selected.display()).into()),
            _ => Err(format!("ambiguous copied Cargo artifact for {}", selected.display()).into()),
        }
    }

    /// Whether this build's driver wrote the taken sidecar of the unit
    /// output `path` of `artifact`.
    fn compiled_by_this_driver(
        &self,
        cache: &impl Cache,
        path: &Path,
        artifact: &Artifact,
    ) -> bool {
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            return false;
        };
        let name = if artifact.executable.is_some() {
            Some(stem)
        } else {
            stem.strip_prefix("lib")
        };
        name.and_then(|name| {
            cache
                .read(&oer_build_image_taken::sidecar_path(
                    &path.with_file_name(name),
                ))
                .ok()
        })
        .and_then(|bytes| serde_json::from_slice::<oer_build_image_taken::Sidecar>(&bytes).ok())
        .is_some_and(|sidecar| sidecar.driver_id == self.driver_id)
    }

    fn facts(&self, cache: &impl Cache, artifact: &Artifact, manifest: &Path) -> Result<Value> {
        let path = self.artifact(cache, artifact)?;
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or("invalid artifact name")?;
        let name = if artifact.executable.is_some() {
            stem
        } else {
            stem.strip_prefix("lib")
                .ok_or("invalid Rust library name")?
        };
        let sidecar = path.with_file_name(format!("{name}{SUFFIX}"));
        // An ordinary rustc rebuild can overwrite this unit without
        // changing its metadata hash. Its older facts must not survive.
        let written = cache.modified(&sidecar)?;
        // An uplift copy is newer than its facts by construction. Freshness
        // belongs to the unit's own outputs, not Cargo's later copies.
        for file in artifact
            .filenames
            .iter()
            .filter(|file| file.parent() == path.parent())
            .chain(std::iter::once(&path))
        {
            if written < cache.modified(file)? {
                return Err("compiler facts predate the artifact".into());
            }
        }
        let report = self.validate(cache, &sidecar, manifest)?;
        if let Some(binary) = &artifact.executable
            && report["binary_sha256"] != cache.digest(binary)?
        {
            return Err("binary compiler facts do not match the ELF".into());
        }
        Ok(report)
    }

    /// The taken sidecar `artifact`'s unit has beside its output.
    fn taken_sidecar(&self, cache: &impl Cache, artifact: &Artifact) -> Result<PathBuf> {
        let path = self.artifact(cache, artifact)?;
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or("invalid artifact name")?;
        let name = if artifact.executable.is_some() {
            stem
        } else {
            stem.strip_prefix("lib")
                .ok_or("invalid Rust library name")?
        };
        Ok(oer_build_image_taken::sidecar_path(
            &path.with_file_name(name),
        ))
    }

    /// The hash of the Cargo unit that made `artifact`: the name of the
    /// unit's directory, above the `out` its outputs lie in.
    fn unit_hash(&self, cache: &impl Cache, artifact: &Artifact) -> Result<String> {
        let path = self.artifact(cache, artifact)?;
        Ok(path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|hash| hash.to_str())
            .filter(|hash| valid_hash(hash))
            .ok_or("invalid Cargo unit hash")?
            .to_owned())
    }

    fn collect(
        &self,
        cache: &impl Cache,
        messages: &[u8],
        stage: &str,
    ) -> Result<(Report, BTreeSet<(String, String)>)> {
        let mut report = Report::new(self.limit);
        let mut missing = BTreeSet::new();
        // Each unit's taken sidecar, and each binary's list, by its path:
        // the unit's package id and hash.
        let mut units: BTreeMap<PathBuf, (String, String)> = BTreeMap::new();
        let mut links = Vec::new();
        for line in messages
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let artifact: Artifact = serde_json::from_slice(line)?;
            if artifact.reason != "compiler-artifact" {
                continue;
            }
            let mut coverage = Coverage {
                stage: stage.into(),
                package_id: artifact.package_id.clone(),
                target: artifact.target.name.clone(),
                features: artifact.features.clone(),
                status: String::new(),
                facts: None,
                error: None,
            };
            if artifact
                .target
                .kind
                .iter()
                .any(|kind| kind == "custom-build" || kind == "proc-macro")
                || !artifact.filenames.iter().any(|path| {
                    path.starts_with(&self.release) || path.starts_with(&self.intermediates)
                })
            {
                coverage.status = "host (ordinary rustc)".into();
            } else if let Some(package) = self.packages.get(&artifact.package_id) {
                if cache.canonical(&artifact.manifest_path)? != package.manifest_path {
                    return Err("Cargo artifact manifest differs from workspace metadata".into());
                }
                match self.facts(cache, &artifact, &package.manifest_path) {
                    Ok(facts) => {
                        coverage.status = "checked".into();
                        coverage.facts = Some(facts);
                    }
                    Err(error) => {
                        missing.insert((package.name.clone(), self.unit_hash(cache, &artifact)?));
                        coverage.status = "missing compiler facts".into();
                        coverage.error = Some(error.to_string());
                    }
                }
            } else {
                coverage.status = "outside workspace".into();
            }
            // Every unit compiled for the target has its taken sidecar, the
            // workspace's and its dependencies', which a link it is in
            // reads; a binary's link has its list beside its output.
            if coverage.status != "host (ordinary rustc)" {
                let unit = (
                    artifact.package_id.clone(),
                    self.unit_hash(cache, &artifact)?,
                );
                units.insert(self.taken_sidecar(cache, &artifact)?, unit.clone());
                if artifact.executable.is_some() {
                    let list =
                        oer_build_image_stack::taken::list_path(&self.artifact(cache, &artifact)?);
                    units.insert(list.clone(), unit);
                    links.push((artifact.target.name.clone(), list));
                }
            }
            report.crates.push(coverage);
        }
        for (binary, list) in links {
            let fact = oer_build_image_stack::taken::assemble(&list, &Files(cache))?;
            // A unit of the build is rebuilt; a toolchain's archive is not.
            for unit in fact.missing() {
                if let Some((package_id, hash)) = units.get(&unit.file) {
                    let name = self
                        .name(package_id)
                        .ok_or("a Cargo package id without a name")?;
                    missing.insert((name.to_owned(), hash.clone()));
                }
            }
            report.taken.push(oer_build_image_stack::taken::Link {
                stage: stage.into(),
                binary,
                fact,
            });
        }
        report.sort();
        Ok((report, missing))
    }

    /// Remove the fingerprint of each unit `(package name, hash)`.
    fn invalidate(&self, cache: &impl Cache, units: &BTreeSet<(String, String)>) -> Result<()> {
        for (name, hash) in units {
            if !valid_hash(hash) {
                return Err("invalid Cargo unit hash".into());
            }
            eprintln!("compiler facts: rebuilding {name} for missing compiler facts");
            cache.remove_directory(&self.unit_directories(name).join(hash).join("fingerprint"))?;
        }
        Ok(())
    }

    /// The report of the build `run` makes (its Cargo messages), made once
    /// more after the units whose facts are missing are invalidated, and
    /// then given with what is still missing named.
    fn repaired(
        &self,
        cache: &impl Cache,
        stage: &str,
        mut run: impl FnMut() -> Result<Vec<u8>>,
    ) -> Result<Report> {
        let (report, missing) = self.collect(cache, &run()?, stage)?;
        if missing.is_empty() {
            return Ok(report);
        }
        self.invalidate(cache, &missing)?;
        let (report, missing) = self.collect(cache, &run()?, stage)?;
        if !missing.is_empty() {
            eprintln!("warning: large-values: missing compiler facts after retry: {missing:?}");
        }
        Ok(report)
    }
}

/// What one Cargo build is: the workspace, the cache of compiler facts, and
/// the target and profile it builds for.
pub(crate) struct CargoBuild<'a> {
    pub(crate) root: &'a Path,
    pub(crate) cache: &'a Path,
    pub(crate) target: &'a str,
    pub(crate) profile: &'a str,
}

/// Run Cargo, restoring only workspace package fingerprints whose exact
/// artifacts lack current facts. Cargo messages include newly built and Fresh units.
pub(crate) fn build(
    parent: Parent,
    command: &mut Program,
    log: &BuildLog<'_>,
    cargo: &CargoBuild<'_>,
    stage: &str,
    output: &Path,
    compiles: &mut Vec<oer_build_image_report::steps::Step>,
) -> Result<Report> {
    let collector = Collector::new(parent, cargo, command)?;
    let messages = output.join(format!("{stage}-compiler-artifacts.jsonl"));
    if !command
        .get_args()
        .any(|argument| argument.to_string_lossy().starts_with("--message-format"))
    {
        command.arg("--message-format=json-render-diagnostics");
    }
    collector.repaired(&HostCache, stage, || {
        command.stdout(fs::File::create(&messages)?);
        let lines = log.run(command, &format!("build {stage}"))?;
        // Cargo's own figure: what it took, the link within.
        let took = oer_build_image_report::steps::cargo_figure(&lines)
            .ok_or_else(|| format!("build {stage}: cargo printed no `Finished` line"))?;
        compiles.push(oer_build_image_report::steps::Step {
            name: format!("{stage}: cargo build (cargo's figure)"),
            took,
        });
        Ok(fs::read(&messages)?)
    })
}

#[cfg(test)]
mod tests;
