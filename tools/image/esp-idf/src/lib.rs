//! Build ESP-IDF projects of the firmware catalog against a chip's pinned
//! ESP-IDF: peers, vendor references and each chip's second-stage
//! bootloader (`oer_tools_image_build::esp_idf::catalog`). Every build uses the
//! ESP-IDF revision pinned by the chip's `artifacts.toml`, checked out once
//! per host in the user's cache (`$OER_IDF_CACHE`, default
//! `~/.cache/open-esp-radio/esp-idf`) below `<revision>-<pins>/`, where
//! `<pins>` identifies every pinned source. Each IDF submodule whose
//! upstream repository is itself a pinned source is checked out at the
//! pinned revision instead and recorded in the tree's index, so the IDF
//! submodule check keeps it; every pinned artifact in such a submodule is
//! verified. After linking, every archive of the image named like a pinned
//! artifact must be that artifact. The IDF tools live in the cache's
//! `idf-tools`, apart from any user installation. Every checkout shares the
//! cache: preparing a tree or installing tools holds its lock exclusively,
//! and a build holds it shared, so no build sees a tree or Python environment
//! change under it. A checkout's former `target/vendor-firmware/esp-idf` and
//! `idf-tools` are removed on its first build from the cache. Outputs land in `target/vendor-firmware/<chip>/<app>/` with a
//! `build.json` recording the pins and the image digest.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

use oer_tools_os_durable::{FileSystem, Host, Kind};
use oer_tools_os_process::Parent;
use oer_tools_pins_artifacts::GitPin;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Record of one project build, next to its `build/` directory.
const BUILD_RECORD: &str = "build.json";
/// Build root, relative to the repository root.
const OUTPUT: &str = "target/vendor-firmware";
/// Pinned source id of the ESP-IDF tree.
const IDF_SOURCE: &str = "esp-idf";
/// IDF tool installation below the cache.
const TOOLS: &str = "idf-tools";
/// The ESP-IDF tree that configured a project's build directory.
const CONFIGURED_TREE: &str = "configured-tree";
/// The recipe that last configured a project's outputs.
const CONFIGURED_RECIPE: &str = "configured-recipe";
/// The configuration fragment rendered from the chip's facts, in the output
/// directory; a project lists it among its `SDKCONFIG_DEFAULTS` through the
/// environment variable [`FACTS_DEFAULTS_VARIABLE`].
const FACTS_DEFAULTS: &str = "sdkconfig.facts";
/// The variable naming [`FACTS_DEFAULTS`] to the project's `CMakeLists.txt`.
const FACTS_DEFAULTS_VARIABLE: &str = "OER_SDKCONFIG_FACTS";

/// Marker of a completed tool installation for one ESP-IDF tree and chip.
const TOOLS_MARKER: &str = ".oer-installed";
/// Extension of the archives the image links.
const ARCHIVE_EXTENSION: &str = ".a";

/// Make `directory` a checkout of `repository` at `revision`, fetching only
/// that commit. The checkout's `origin` is `repository`, so git resolves
/// relative submodule URLs against the upstream rather than the directory.
fn checkout(parent: Parent, directory: &Path, repository: &str, revision: &str) -> Result<()> {
    if oer_tools_repository_checkout::git::text(parent, directory, ["rev-parse", "HEAD"])
        .is_ok_and(|head| head == revision)
        && directory.join(".git").exists()
    {
        if oer_tools_repository_checkout::git::text(
            parent,
            directory,
            ["remote", "get-url", "origin"],
        )
        .is_err()
        {
            oer_tools_repository_checkout::git::text(
                parent,
                directory,
                ["remote", "add", "origin", repository],
            )?;
            // Submodules initialized without an origin resolved against the
            // directory; take their URLs from `.gitmodules` again.
            if directory.join(".gitmodules").is_file() {
                oer_tools_repository_checkout::git::text(
                    parent,
                    directory,
                    ["submodule", "sync", "--quiet"],
                )?;
            }
        }
        return Ok(());
    }
    if directory.exists() {
        std::fs::remove_dir_all(directory)?;
    }
    std::fs::create_dir_all(directory)?;
    oer_tools_repository_checkout::git::text(parent, directory, ["init", "--quiet"])?;
    oer_tools_repository_checkout::git::text(
        parent,
        directory,
        ["remote", "add", "origin", repository],
    )?;
    oer_tools_repository_checkout::git::text(
        parent,
        directory,
        ["fetch", "--quiet", "--depth", "1", "origin", revision],
    )?;
    oer_tools_repository_checkout::git::text(
        parent,
        directory,
        ["checkout", "--quiet", "FETCH_HEAD"],
    )?;
    Ok(())
}

/// `url` of a submodule, resolved against the superproject `repository` as
/// git resolves relative submodule URLs, without a `.git` suffix.
fn resolve(repository: &str, url: &str) -> String {
    let mut base = repository.trim_end_matches('/').to_owned();
    let mut rest = url;
    loop {
        if let Some(next) = rest.strip_prefix("../") {
            if let Some(index) = base.rfind('/') {
                base.truncate(index);
            }
            rest = next;
        } else if let Some(next) = rest.strip_prefix("./") {
            rest = next;
        } else {
            break;
        }
    }
    if rest.len() == url.len() {
        normalize(url)
    } else {
        normalize(&format!("{base}/{rest}"))
    }
}

/// `repository` without a trailing slash or `.git` suffix.
fn normalize(repository: &str) -> String {
    repository
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_owned()
}

/// Submodule paths of `tree` by resolved upstream repository.
fn submodules(parent: Parent, tree: &Path, repository: &str) -> Result<BTreeMap<String, String>> {
    let listing = oer_tools_repository_checkout::git::text(
        parent,
        tree,
        [
            "config",
            "--file",
            ".gitmodules",
            "--get-regexp",
            r"^submodule\..*\.(path|url)$",
        ],
    )?;
    let (mut paths, mut urls) = (BTreeMap::new(), BTreeMap::new());
    for line in listing.lines() {
        let (key, value) = line.split_once(' ').ok_or("malformed .gitmodules")?;
        if let Some(name) = key.strip_suffix(".path") {
            paths.insert(name.to_owned(), value.to_owned());
        } else if let Some(name) = key.strip_suffix(".url") {
            urls.insert(name.to_owned(), resolve(repository, value));
        }
    }
    Ok(urls
        .into_iter()
        .filter_map(|(name, url)| Some((url, paths.get(&name)?.clone())))
        .collect())
}

#[derive(Clone, Serialize, serde::Deserialize)]
struct Override {
    source: String,
    submodule: String,
    revision: String,
}

/// Check out the pinned ESP-IDF with its pinned submodules; returns the tree
/// and the submodules replaced.
fn prepare_tree(parent: Parent, cache: &Path, pins: &[GitPin]) -> Result<(PathBuf, Vec<Override>)> {
    let idf = pins
        .iter()
        .find(|p| p.id == IDF_SOURCE)
        .ok_or_else(|| format!("no `{IDF_SOURCE}` source pinned"))?;
    let tree = cache.join(tree_name(pins, &idf.revision));
    checkout(parent, &tree, &idf.repository, &idf.revision)?;
    let modules = submodules(parent, &tree, &idf.repository)?;
    let mut overrides = vec![];
    for pin in pins.iter().filter(|p| p.id != IDF_SOURCE) {
        let repository = normalize(&pin.repository);
        let Some(path) = modules.get(&repository) else {
            continue;
        };
        let directory = tree.join(path);
        checkout(parent, &directory, &pin.repository, &pin.revision)?;
        oer_tools_repository_checkout::git::text(
            parent,
            &tree,
            [
                "update-index",
                "--cacheinfo",
                &format!("160000,{},{path}", pin.revision),
            ],
        )?;
        oer_tools_repository_checkout::git::text(
            parent,
            &tree,
            ["submodule", "init", "--quiet", path],
        )?;
        for (artifact, sha256) in &pin.artifacts {
            let actual = oer_tools_os_durable::sha256_file(
                &oer_tools_os_durable::Host,
                &directory.join(artifact),
            )?;
            if &actual != sha256 {
                return Err(format!("{path}/{artifact}: sha256 {actual}, pinned {sha256}").into());
            }
        }
        overrides.push(Override {
            source: pin.id.clone(),
            submodule: path.clone(),
            revision: pin.revision.clone(),
        });
    }
    Ok((tree, overrides))
}

/// Run `script` with `env` under `parent`, its output into `log`.
fn bash(parent: Parent, script: &str, env: &[(&str, &Path)], log: &Path) -> Result<()> {
    let file = std::fs::File::create(log)?;
    let mut command = oer_tools_os_process::Program::new("bash");
    command
        .args(["-ec", script])
        .envs(env.iter().map(|(k, v)| (*k, v.as_os_str())))
        .stdout(file.try_clone()?)
        .stderr(file);
    let status = oer_tools_os_process::owned::Child::spawn(parent, &mut command)?.wait()?;
    if !status.success() {
        return Err(format!("command failed; see {}", log.display()).into());
    }
    Ok(())
}

/// The host-wide cache of ESP-IDF trees and tools.
pub fn cache_directory() -> Result<PathBuf> {
    oer_tools_os_durable::xdg::esp_idf_cache()
}

/// Directory name of the tree prepared for `pins`: the IDF revision and a
/// digest of every pinned source, so trees with different submodule pins
/// never share a directory and a prepared tree never changes.
fn tree_name(pins: &[GitPin], revision: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let mut sources = pins
        .iter()
        .map(|pin| {
            format!(
                "{} {} {}\n",
                pin.id,
                normalize(&pin.repository),
                pin.revision
            )
        })
        .collect::<Vec<_>>();
    sources.sort();
    // The name carries the digest's first six bytes.
    let [b0, b1, b2, b3, b4, b5, ..] =
        <[u8; 32]>::from(Sha256::digest(sources.concat().as_bytes()));
    let digest = hex::encode([b0, b1, b2, b3, b4, b5]);
    format!("{revision}-{digest}")
}

/// Remove this checkout's own ESP-IDF tree and tools from before the cache.
fn remove_checkout_copies(root: &Path) {
    for name in [IDF_SOURCE, TOOLS] {
        let directory = root.join(OUTPUT).join(name);
        if directory.is_dir() {
            eprintln!(
                "vendor firmware: removing {} (the ESP-IDF now lives in the shared cache)",
                directory.display()
            );
            if let Err(error) = std::fs::remove_dir_all(&directory) {
                eprintln!(
                    "vendor firmware: cannot remove {}: {error}",
                    directory.display()
                );
            }
        }
    }
}

/// The marker of the tool installation of `tree` for `chip`. ESP-IDF records
/// the targets it installed per tree path, and export demands every target's
/// tools for a path it has no record of, so each tree (one per set of pins)
/// runs its own installation.
fn tools_marker(tools: &Path, tree: &Path, chip: &str) -> Result<PathBuf> {
    let tree_name = tree
        .file_name()
        .ok_or("the ESP-IDF tree has no directory name")?
        .to_string_lossy();
    Ok(tools.join(format!("{TOOLS_MARKER}-{tree_name}-{chip}")))
}

/// Install the IDF tools of `tree` for `chip` once per tree.
fn install_tools(
    parent: Parent,
    cache: &Path,
    tree: &Path,
    chip: &str,
    revision: &str,
) -> Result<PathBuf> {
    let tools = cache.join(TOOLS);
    let marker = tools_marker(&tools, tree, chip)?;
    if !marker.is_file() {
        std::fs::create_dir_all(&tools)?;
        bash(
            parent,
            r#""$IDF_PATH/install.sh" "$OER_CHIP""#,
            &[
                ("IDF_PATH", tree),
                ("IDF_TOOLS_PATH", &tools),
                ("OER_CHIP", Path::new(chip)),
            ],
            &tools.join(format!("install-{revision}.log")),
        )?;
        std::fs::write(&marker, "")?;
    }
    Ok(tools)
}

/// Archives the linker map `map` names below `tree` that a pinned artifact
/// describes but that differ from it. A linked archive is described by a pin
/// when its path ends with the pinned path relative to the pin's checkout:
/// `<chip>/libphy.a` keeps another chip's `libphy.a` apart, and a
/// pin without a directory, such as `libble_app.a`, matches by file name.
fn unpinned_archives(
    fs: &dyn FileSystem,
    map: &str,
    tree: &Path,
    pins: &[GitPin],
) -> Result<Vec<String>> {
    let tree = tree.to_string_lossy();
    let mut linked = std::collections::BTreeSet::new();
    for token in map.split(|c: char| c.is_whitespace() || c == '(' || c == ')') {
        if token.starts_with(tree.as_ref()) && token.ends_with(ARCHIVE_EXTENSION) {
            linked.insert(token.to_owned());
        }
    }
    let mut unpinned = vec![];
    for archive in linked {
        let digests = pins
            .iter()
            .flat_map(|pin| &pin.artifacts)
            .filter(|(path, _)| archive.ends_with(&format!("/{}", path.trim_start_matches('/'))))
            .map(|(_, sha256)| sha256.as_str())
            .collect::<Vec<_>>();
        if !digests.is_empty()
            && !digests
                .contains(&oer_tools_os_durable::sha256_file(fs, Path::new(&archive))?.as_str())
        {
            unpinned.push(archive);
        }
    }
    Ok(unpinned)
}

/// `build.json` of one built project.
#[derive(Serialize, serde::Deserialize)]
pub struct Build {
    pub chip: String,
    pub project: String,
    pub idf_revision: String,
    /// The ESP-IDF tree the build used; absent in records before the cache.
    #[serde(default)]
    pub idf_tree: Option<PathBuf>,
    overrides: Vec<Override>,
    pub application: String,
    pub application_sha256: String,
    pub elf: String,
    /// The [`recipe`] the build followed.
    pub recipe: String,
}

/// One ESP-IDF project to build: its directory and its target chip.
pub struct Project {
    pub name: String,
    pub source: PathBuf,
    pub chip: String,
    /// Files outside the project directory its build reads (a shared
    /// source or configuration), relative to that directory: each takes part
    /// in the project's [`recipe`].
    pub shared: Vec<PathBuf>,
}

/// Output directory of `project`, holding `build/`, `sdkconfig` and
/// `build.json`.
pub fn output(root: &Path, project: &Project) -> PathBuf {
    root.join(OUTPUT).join(&project.chip).join(&project.name)
}

/// SHA-256 of what a build of `project` against the `artifacts.toml` of
/// `pins` follows from: the pinned ESP-IDF tree (the IDF
/// revision and every pinned source) and each file below the project
/// directory with its contents, each of its [`Project::shared`] files
/// (such as another project's source) with its contents, and the
/// configuration its chip's facts give it ([`FactsDefaults`]); a shared file
/// that cannot be read is an error.
pub fn recipe(fs: &dyn FileSystem, root: &Path, pins: &str, project: &Project) -> Result<String> {
    project_recipe(
        fs,
        &oer_tools_pins_artifacts::git_pins(fs, root, pins)?,
        &project.source,
        &project.shared,
        facts_defaults(&project.chip)?.as_ref(),
    )
}

/// The configuration a tracked chip gives its peer builds: its module's
/// flash size, which the bootloader the build writes must describe, and the
/// vendor SDK's one partition table of the chip, at the offset its second
/// stage reads it at (`oer-tools-vendor-boot-chain`).
pub struct FactsDefaults {
    flash_size_mib: u32,
    partition_table_offset: u32,
    /// The table's CSV, relative to the repository root.
    partitions: String,
    /// The CSV's text, as the boot chain reads it.
    table: &'static str,
}

impl FactsDefaults {
    /// The fragment that names the table at `partitions` (the repository's
    /// root joined to [`FactsDefaults::partitions`] for a build; that path
    /// alone for the recipe, so the recipe does not depend on where the
    /// checkout lies).
    fn render(&self, partitions: &Path) -> String {
        // SOURCE: ESP-IDF 4d80c1b2 `components/esptool_py/Kconfig.projbuild`,
        // choice `ESPTOOLPY_FLASHSIZE`; `components/partition_table/Kconfig.projbuild`,
        // choice `PARTITION_TABLE_TYPE` (`PARTITION_TABLE_CUSTOM`),
        // `PARTITION_TABLE_CUSTOM_FILENAME` and `PARTITION_TABLE_OFFSET`.
        format!(
            "# Rendered by oer-tools-image-esp-idf from the chip's facts; do not edit.\n\
             CONFIG_ESPTOOLPY_FLASHSIZE_{}MB=y\n\
             CONFIG_PARTITION_TABLE_CUSTOM=y\n\
             CONFIG_PARTITION_TABLE_CUSTOM_FILENAME=\"{}\"\n\
             CONFIG_PARTITION_TABLE_OFFSET={:#x}\n",
            self.flash_size_mib,
            partitions.display(),
            self.partition_table_offset,
        )
    }
}

/// The configuration chip `chip`'s tracked facts give its peer builds.
/// `None` for a chip without tracked facts (the ESP32-C5 peer's), whose
/// project states its own.
pub fn facts_defaults(chip: &str) -> Result<Option<FactsDefaults>> {
    if !oer_tools_chip_facts::tracked::ids().contains(&chip) {
        return Ok(None);
    }
    let (facts, _) =
        oer_tools_chip_facts::tracked::facts(chip).map_err(|error| error.to_string())?;
    let flash_mib = facts
        .memory_mib(oer_tools_chip_facts::DeviceRole::Flash)
        .ok_or_else(|| format!("{chip}'s facts fit no sized flash, which a peer build needs"))?;
    let (stage, _) = oer_tools_vendor_boot_chain::tracked::second_stage(chip)
        .map_err(|error| error.to_string())?;
    let partitions = oer_tools_vendor_boot_chain::partitions::file(chip);
    let table = oer_tools_vendor_boot_chain::tracked::text(&partitions)
        .ok_or_else(|| format!("{partitions} is not a tracked file"))?;
    // SOURCE: ESP-IDF 4d80c1b2 `components/esptool_py/Kconfig.projbuild`,
    // choice `ESPTOOLPY_FLASHSIZE`: 1, 2, 4, 8, 16, 32, 64 and 128 MB.
    if ![1, 2, 4, 8, 16, 32, 64, 128].contains(&flash_mib) {
        return Err(format!("ESP-IDF has no flash size of {flash_mib} MiB").into());
    }
    Ok(Some(FactsDefaults {
        flash_size_mib: flash_mib,
        partition_table_offset: stage.partition_table,
        partitions,
        table,
    }))
}

fn project_recipe(
    fs: &dyn FileSystem,
    pins: &[GitPin],
    source: &Path,
    shared: &[PathBuf],
    facts: Option<&FactsDefaults>,
) -> Result<String> {
    let revision = &pins
        .iter()
        .find(|pin| pin.id == IDF_SOURCE)
        .ok_or("the pins name no ESP-IDF source")?
        .revision;
    let mut files = vec![];
    project_files(fs, source, Path::new(""), &mut files)?;
    files.sort();
    let mut text = format!("tree {}\n", tree_name(pins, revision));
    for file in files {
        let digest = oer_tools_os_durable::sha256_file(fs, &source.join(&file))?;
        text.push_str(&format!("{digest} {}\n", file.display()));
    }
    let mut shared = shared.to_vec();
    shared.sort();
    for file in shared {
        let path = source.join(&file);
        let digest = oer_tools_os_durable::sha256_file(fs, &path)
            .map_err(|error| format!("shared file {}: {error}", path.display()))?;
        text.push_str(&format!("{digest} shared {}\n", file.display()));
    }
    if let Some(facts) = facts {
        let fragment = facts.render(Path::new(&facts.partitions));
        let digest = oer_tools_os_durable::sha256_bytes(fragment.as_bytes());
        text.push_str(&format!("{digest} facts {FACTS_DEFAULTS}\n"));
        let digest = oer_tools_os_durable::sha256_bytes(facts.table.as_bytes());
        text.push_str(&format!("{digest} facts {}\n", facts.partitions));
    }
    Ok(oer_tools_os_durable::sha256_bytes(text.as_bytes()))
}

/// Every file below `directory`, relative to the project root.
/// A directory entry is what it names itself, a link not followed (as
/// `DirEntry::file_type`).
fn project_files(
    fs: &dyn FileSystem,
    base: &Path,
    relative: &Path,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    for name in fs.read_dir(&base.join(relative))? {
        let path = relative.join(name);
        if fs.symlink_metadata(&base.join(&path))?.kind == Kind::Directory {
            project_files(fs, base, &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// Build `projects` against the ESP-IDF and vendor archives pinned by the
/// `artifacts.toml` of `pins`, each for its own target chip, and write their
/// `build.json`. An image linking an archive named like a pinned artifact but
/// differing from it is refused.
/// The ESP-IDF revision and tree of the previous build in `output`, if any.
/// Whether the build directory below `output` was configured by another
/// ESP-IDF tree than `tree` at `revision`. CMake rejects such a cache, and the
/// generated sdkconfig follows that tree. The configuring tree is recorded
/// before each build, so a failed build is recognised too.
fn configured_by_another_tree(
    fs: &dyn FileSystem,
    output: &Path,
    revision: &str,
    tree: &Path,
) -> bool {
    built_tree(fs, output)
        .is_some_and(|built| built != (revision.to_owned(), Some(tree.to_owned())))
        || read_text(fs, &output.join(CONFIGURED_TREE))
            .is_some_and(|previous| Path::new(&previous) != tree)
}

/// The text of the file `path`: `None` when it cannot be read or is not
/// UTF-8, as `std::fs::read_to_string(..).ok()`.
fn read_text(fs: &dyn FileSystem, path: &Path) -> Option<String> {
    String::from_utf8(fs.read(path).ok()?).ok()
}

fn built_tree(fs: &dyn FileSystem, output: &Path) -> Option<(String, Option<PathBuf>)> {
    let record: Build = serde_json::from_slice(&fs.read(&output.join(BUILD_RECORD)).ok()?).ok()?;
    Some((record.idf_revision, record.idf_tree))
}

/// Prepare `output` for a build of `recipe` before it starts. The previous
/// record is removed, so a failed build leaves none that a later rollback of
/// the sources could take for this one. The recipe the outputs were last
/// configured by is kept apart from the record: when it differs, the
/// sdkconfig starts afresh, since ESP-IDF applies `sdkconfig.defaults` only
/// to options an existing sdkconfig lacks.
fn configure_recipe(fs: &dyn FileSystem, output: &Path, recipe: &str) -> Result<()> {
    oer_tools_os_durable::create_directories(
        fs,
        output,
        oer_tools_os_durable::jsonl::Durability::Cached,
    )?;
    remove_if_present(fs, &output.join(BUILD_RECORD))?;
    let marker = output.join(CONFIGURED_RECIPE);
    if read_text(fs, &marker).as_deref() != Some(recipe) {
        remove_if_present(fs, &output.join("sdkconfig"))?;
    }
    write(fs, &marker, recipe.as_bytes())
}

/// Write `bytes` as the file `path` in `fs`, a plain write as
/// `std::fs::write` makes: a new file, or the one already there emptied and
/// written. A directory under the name is refused.
fn write(fs: &dyn FileSystem, path: &Path, bytes: &[u8]) -> Result<()> {
    oer_tools_os_durable::write(fs, path, bytes, oer_tools_os_durable::NEW_FILE_MODE)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

/// Remove the directory or file `path`; nothing there is no error.
fn remove_if_present(fs: &dyn FileSystem, path: &Path) -> Result<()> {
    let removed = if matches!(fs.kind(path), Ok(Some(Kind::Directory))) {
        fs.remove_dir_all(path)
    } else {
        fs.remove_file(path)
    };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

pub fn build(parent: Parent, root: &Path, pins: &str, projects: &[Project]) -> Result<Vec<Build>> {
    let recipes = projects
        .iter()
        .map(|project| recipe(&Host, root, pins, project))
        .collect::<Result<Vec<_>>>()?;
    let pins = oer_tools_pins_artifacts::git_pins(&Host, root, pins)?;
    let cache = cache_directory()?;
    std::fs::create_dir_all(&cache)?;
    use oer_tools_os_process::lock::{FileLock, Mode, Moved};
    // Exclusive while the tree and tools may change, then shared for the
    // builds; the lock is downgraded in place.
    let mut lock = FileLock::acquire(
        &cache.join(".lock"),
        Mode::Exclusive,
        Moved::Variables(&oer_tools_os_durable::xdg::ESP_IDF_CACHE_VARIABLES),
    )?;
    let (tree, overrides) = prepare_tree(parent, &cache, &pins)?;
    let revision = oer_tools_repository_checkout::git::text(parent, &tree, ["rev-parse", "HEAD"])?;
    let mut tools = PathBuf::new();
    for project in projects {
        tools = install_tools(parent, &cache, &tree, &project.chip, &revision)?;
    }
    lock.downgrade()?;
    remove_checkout_copies(root);
    let mut builds = Vec::with_capacity(projects.len());
    for (project, recipe) in projects.iter().zip(recipes) {
        let name = &project.name;
        let chip = &project.chip;
        let output = output(root, project);
        let build = output.join("build");
        if configured_by_another_tree(&Host, &output, &revision, &tree) {
            remove_if_present(&Host, &build)?;
            remove_if_present(&Host, &output.join("sdkconfig"))?;
        }
        configure_recipe(&Host, &output, &recipe)?;
        let facts = facts_defaults(chip)?
            .map(|facts| -> Result<PathBuf> {
                let path = output.join(FACTS_DEFAULTS);
                std::fs::write(&path, facts.render(&root.join(&facts.partitions)))?;
                Ok(path)
            })
            .transpose()?;
        std::fs::write(
            output.join(CONFIGURED_TREE),
            tree.to_string_lossy().as_bytes(),
        )?;
        // `--preview`: the pinned IDF lists the chip as a preview target.
        bash(
            parent,
            r#". "$IDF_PATH/export.sh" >/dev/null
idf.py --preview -C "$OER_PROJECT" -B "$OER_BUILD" -DIDF_TARGET="$OER_CHIP" -DSDKCONFIG="$OER_SDKCONFIG" build"#,
            &[
                (
                    FACTS_DEFAULTS_VARIABLE,
                    facts.as_deref().unwrap_or(Path::new("")),
                ),
                ("IDF_PATH", &tree),
                ("IDF_TOOLS_PATH", &tools),
                ("OER_PROJECT", &project.source),
                ("OER_BUILD", &build),
                ("OER_CHIP", Path::new(chip)),
                ("OER_SDKCONFIG", &output.join("sdkconfig")),
            ],
            &output.join("build.log"),
        )?;
        let description: serde_json::Value =
            serde_json::from_slice(&std::fs::read(build.join("project_description.json"))?)?;
        let application = build.join(described(&description, "app_bin")?);
        let elf = build.join(described(&description, "app_elf")?);
        let map = std::fs::read_to_string(elf.with_extension("map"))?;
        let unpinned = unpinned_archives(&Host, &map, &tree, &pins)?;
        if !unpinned.is_empty() {
            return Err(format!("{name} links unpinned archives: {}", unpinned.join(", ")).into());
        }
        let record = Build {
            chip: chip.to_owned(),
            project: name.to_owned(),
            idf_revision: revision.clone(),
            idf_tree: Some(tree.clone()),
            overrides: overrides.clone(),
            application_sha256: oer_tools_os_durable::sha256_file(&Host, &application)?,
            application: application.display().to_string(),
            elf: elf.display().to_string(),
            recipe,
        };
        let mut bytes = serde_json::to_vec_pretty(&record)?;
        bytes.push(b'\n');
        std::fs::write(output.join(BUILD_RECORD), bytes)?;
        builds.push(record);
    }
    // The builds and their records stand whatever the release answers: its
    // failure is reported beside them.
    if let Err(error) = lock.release() {
        eprintln!("the ESP-IDF builds are done; their cache's lock was not released: {error}");
    }
    Ok(builds)
}

/// The file name `key` holds in a build's `project_description.json`.
fn described<'a>(description: &'a serde_json::Value, key: &str) -> Result<&'a str> {
    description
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("project description lacks `{key}`").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    #[test]
    fn a_project_description_without_a_key_is_refused_by_its_name() {
        let description = serde_json::json!({ "app_bin": "app.bin", "app_elf": 7 });
        assert_eq!(described(&description, "app_bin").unwrap(), "app.bin");
        for (description, key) in [
            (&description, "app_elf"),
            (&description, "app_map"),
            (&serde_json::json!(["app_bin"]), "app_bin"),
        ] {
            let error = described(description, key).unwrap_err().to_string();
            assert_eq!(error, format!("project description lacks `{key}`"));
        }
    }

    #[test]
    fn relative_submodule_urls_resolve_against_the_superproject() {
        let idf = "https://github.com/espressif/esp-idf";
        assert_eq!(
            resolve(idf, "../../espressif/esp-phy-lib.git"),
            "https://github.com/espressif/esp-phy-lib"
        );
        assert_eq!(
            resolve(idf, "https://github.com/espressif/esp-coex-lib.git"),
            "https://github.com/espressif/esp-coex-lib"
        );
        assert_eq!(
            normalize("https://github.com/espressif/esp-phy-lib/"),
            "https://github.com/espressif/esp-phy-lib"
        );
    }

    #[test]
    fn each_tree_installs_its_own_tools() {
        let tools = Path::new("/cache/idf-tools");
        let marker = |tree: &str| tools_marker(tools, Path::new(tree), "chip-b").unwrap();
        assert_ne!(marker("/cache/abc-01"), marker("/cache/abc-02"));
        assert_eq!(marker("/cache/abc-01"), marker("/cache/abc-01"));
        assert_ne!(
            marker("/cache/abc-01"),
            tools_marker(tools, Path::new("/cache/abc-01"), "chip-a").unwrap()
        );
    }

    #[test]
    fn a_failed_build_of_another_tree_is_reconfigured() {
        let fs = Memory::new();
        let output = Path::new("/output");
        let tree = Path::new("/cache/abc-02");
        assert!(!configured_by_another_tree(&fs, output, "abc", tree));
        // A build that failed left no record, only the tree that configured it.
        fs.put(&output.join(CONFIGURED_TREE), b"/cache/abc-01")
            .unwrap();
        assert!(configured_by_another_tree(&fs, output, "abc", tree));
        fs.put(&output.join(CONFIGURED_TREE), b"/cache/abc-02")
            .unwrap();
        assert!(!configured_by_another_tree(&fs, output, "abc", tree));
        // A record of another revision is another tree too.
        fs.put(
            &output.join(BUILD_RECORD),
            br#"{"chip":"chip-a","project":"p","idf_revision":"abd","idf_tree":"/cache/abc-02","overrides":[],"application":"","application_sha256":"","elf":"","recipe":"r"}"#,
        )
        .unwrap();
        assert!(configured_by_another_tree(&fs, output, "abc", tree));
    }

    #[test]
    fn a_previous_build_reports_its_idf_revision_and_tree() {
        let fs = Memory::new();
        let output = Path::new("/output");
        assert_eq!(built_tree(&fs, output), None);
        let record = Build {
            chip: "chip-a".into(),
            project: "calibration".into(),
            idf_revision: "abc".into(),
            idf_tree: Some("/cache/abc-01".into()),
            overrides: vec![],
            application: String::new(),
            application_sha256: String::new(),
            elf: String::new(),
            recipe: String::new(),
        };
        fs.put(
            &output.join(BUILD_RECORD),
            &serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        assert_eq!(
            built_tree(&fs, output),
            Some(("abc".into(), Some("/cache/abc-01".into())))
        );
        // A record from before the cache names no tree, so its build is redone.
        fs.put(
            &output.join(BUILD_RECORD),
            br#"{"chip":"chip-a","project":"p","idf_revision":"abc","overrides":[],"application":"","application_sha256":"","elf":"","recipe":"r"}"#,
        )
        .unwrap();
        assert_eq!(built_tree(&fs, output), Some(("abc".into(), None)));
        // A record that cannot be parsed is none.
        fs.put(&output.join(BUILD_RECORD), b"{").unwrap();
        assert_eq!(built_tree(&fs, output), None);
    }

    #[test]
    fn a_build_of_another_recipe_drops_the_record_and_the_sdkconfig_first() {
        let fs = Memory::new();
        let output = Path::new("/target/vendor-firmware/chip-a/p");
        let path = |name: &str| output.join(name);
        let kind = |name: &str| fs.kind(&path(name)).unwrap();
        configure_recipe(&fs, output, "old").unwrap();
        assert_eq!(fs.read(&path(CONFIGURED_RECIPE)).unwrap(), b"old");
        fs.put(&path("sdkconfig"), b"old").unwrap();
        fs.put(&path(BUILD_RECORD), b"{}").unwrap();
        // The same recipe keeps the sdkconfig; its record is rewritten after the build.
        configure_recipe(&fs, output, "old").unwrap();
        assert_eq!(kind("sdkconfig"), Some(Kind::File));
        assert_eq!(kind(BUILD_RECORD), None);
        // Another recipe starts the sdkconfig afresh, and when its build
        // fails and the sources roll back, no record confirms the outputs.
        fs.put(&path(BUILD_RECORD), b"{}").unwrap();
        configure_recipe(&fs, output, "new").unwrap();
        assert_eq!((kind("sdkconfig"), kind(BUILD_RECORD)), (None, None));
        assert_eq!(fs.read(&path(CONFIGURED_RECIPE)).unwrap(), b"new");
        fs.put(&path("sdkconfig"), b"new").unwrap();
        configure_recipe(&fs, output, "old").unwrap();
        assert_eq!(kind("sdkconfig"), None);
        assert_eq!(fs.read(&path(CONFIGURED_RECIPE)).unwrap(), b"old");
    }

    #[test]
    fn the_recipe_marker_is_written_over_and_a_directory_under_its_name_is_refused() {
        let fs = Memory::new();
        let output = Path::new("/target/vendor-firmware/chip-a/p");
        let marker = output.join(CONFIGURED_RECIPE);
        configure_recipe(&fs, output, "a longer recipe").unwrap();
        // A shorter recipe leaves nothing of the longer one.
        configure_recipe(&fs, output, "short").unwrap();
        assert_eq!(fs.read(&marker).unwrap(), b"short");
        // A directory under the marker's name stays, with what it holds.
        fs.remove_file(&marker).unwrap();
        fs.put(&marker.join("kept"), b"k").unwrap();
        let error = configure_recipe(&fs, output, "short").unwrap_err();
        assert!(error.to_string().contains(CONFIGURED_RECIPE), "{error}");
        assert_eq!(fs.kind(&marker).unwrap(), Some(Kind::Directory));
        assert_eq!(fs.read(&marker.join("kept")).unwrap(), b"k");
    }

    #[test]
    fn a_directory_or_a_file_is_removed_and_nothing_there_is_no_error() {
        let fs = Memory::new();
        fs.put(Path::new("/output/build/x/y.o"), b"o").unwrap();
        fs.put(Path::new("/output/sdkconfig"), b"s").unwrap();
        remove_if_present(&fs, Path::new("/output/build")).unwrap();
        remove_if_present(&fs, Path::new("/output/sdkconfig")).unwrap();
        remove_if_present(&fs, Path::new("/output/gone")).unwrap();
        assert!(fs.names(Path::new("/output")).unwrap().is_empty());
        // Any other failure is kept.
        fs.put(Path::new("/output/sdkconfig"), b"s").unwrap();
        fs.fail(
            oer_tools_os_durable::Operation::RemoveFile,
            oer_tools_os_durable::Fault::Refuse(oer_tools_os_durable::Errno::ACCESS),
        );
        assert!(remove_if_present(&fs, Path::new("/output/sdkconfig")).is_err());
    }

    #[test]
    fn trees_with_different_pins_never_share_a_directory() {
        let pin = |id: &str, revision: &str| GitPin {
            id: id.into(),
            repository: format!("https://example.invalid/{id}"),
            revision: revision.into(),
            artifacts: vec![],
        };
        let base = [pin("esp-idf", "aa"), pin("esp32-wifi-lib", "bb")];
        let name = tree_name(&base, "aa");
        assert!(name.starts_with("aa-"));
        let reordered = [pin("esp32-wifi-lib", "bb"), pin("esp-idf", "aa")];
        assert_eq!(tree_name(&reordered, "aa"), name);
        let changed = [pin("esp-idf", "aa"), pin("esp32-wifi-lib", "cc")];
        assert_ne!(tree_name(&changed, "aa"), name);
    }

    #[test]
    fn a_recipe_follows_the_project_files_and_the_pinned_tree() {
        let pin = |id: &str, revision: &str| GitPin {
            id: id.into(),
            repository: format!("https://example.invalid/{id}"),
            revision: revision.into(),
            artifacts: vec![],
        };
        let fs = Memory::new();
        let project = Path::new("/project");
        fs.put(&project.join("main/main.c"), b"a").unwrap();
        let pins = [pin("esp-idf", "aa")];
        let recipe = project_recipe(&fs, &pins, project, &[], None).unwrap();
        assert_eq!(
            project_recipe(&fs, &pins, project, &[], None).unwrap(),
            recipe
        );
        assert_ne!(
            project_recipe(&fs, &[pin("esp-idf", "bb")], project, &[], None).unwrap(),
            recipe
        );
        fs.put(&project.join("main/main.c"), b"b").unwrap();
        let changed = project_recipe(&fs, &pins, project, &[], None).unwrap();
        assert_ne!(changed, recipe);
        // A new file takes part, and so does its name.
        fs.put(&project.join("main/other.c"), b"").unwrap();
        let added = project_recipe(&fs, &pins, project, &[], None).unwrap();
        assert_ne!(added, changed);
        fs.remove_file(&project.join("main/other.c")).unwrap();
        fs.put(&project.join("main/renamed.c"), b"").unwrap();
        assert_ne!(
            project_recipe(&fs, &pins, project, &[], None).unwrap(),
            added
        );
        assert!(project_recipe(&fs, &[pin("esp32-wifi-lib", "cc")], project, &[], None).is_err());
    }

    #[test]
    fn the_facts_fragment_takes_part_in_the_recipe() {
        let pins = [GitPin {
            id: "esp-idf".into(),
            repository: "https://example.invalid/esp-idf".into(),
            revision: "aa".into(),
            artifacts: vec![],
        }];
        let fs = Memory::new();
        let project = Path::new("/project");
        fs.put(&project.join("CMakeLists.txt"), b"a").unwrap();
        let facts = facts_defaults("esp32s31").unwrap().unwrap();
        let none = project_recipe(&fs, &pins, project, &[], None).unwrap();
        let with = project_recipe(&fs, &pins, project, &[], Some(&facts)).unwrap();
        assert_ne!(none, with);
        // The flash size, the table's offset, its path and its rows each
        // take part.
        for changed in [
            FactsDefaults {
                flash_size_mib: 8,
                ..facts_defaults("esp32s31").unwrap().unwrap()
            },
            FactsDefaults {
                partition_table_offset: 0x9000,
                ..facts_defaults("esp32s31").unwrap().unwrap()
            },
            FactsDefaults {
                partitions: "elsewhere.csv".into(),
                ..facts_defaults("esp32s31").unwrap().unwrap()
            },
            FactsDefaults {
                table: "otadata, data, ota, 0xd000, 0x2000\n",
                ..facts_defaults("esp32s31").unwrap().unwrap()
            },
        ] {
            assert_ne!(
                project_recipe(&fs, &pins, project, &[], Some(&changed)).unwrap(),
                with
            );
        }
    }

    #[test]
    fn the_fragment_is_the_module_s_flash_and_the_chip_s_table() {
        let (facts, _) = oer_tools_chip_facts::tracked::facts("esp32s31").unwrap();
        let flash_mib = facts
            .memory_mib(oer_tools_chip_facts::DeviceRole::Flash)
            .expect("the S31's flash");
        let (stage, _) = oer_tools_vendor_boot_chain::tracked::second_stage("esp32s31").unwrap();
        let defaults = facts_defaults("esp32s31").unwrap().unwrap();
        let fragment = defaults.render(Path::new("/checkout/soc/espressif/table.csv"));
        assert!(
            fragment.ends_with(&format!(
                "\nCONFIG_ESPTOOLPY_FLASHSIZE_{}MB=y\n\
                 CONFIG_PARTITION_TABLE_CUSTOM=y\n\
                 CONFIG_PARTITION_TABLE_CUSTOM_FILENAME=\"/checkout/soc/espressif/table.csv\"\n\
                 CONFIG_PARTITION_TABLE_OFFSET={:#x}\n",
                flash_mib, stage.partition_table
            )),
            "{fragment}"
        );
        assert_eq!(
            defaults.partitions,
            oer_tools_vendor_boot_chain::partitions::file("esp32s31")
        );
        assert!(facts_defaults("esp32c5").unwrap().is_none());
    }

    #[test]
    fn a_shared_file_takes_part_in_the_recipe() {
        let pins = [GitPin {
            id: "esp-idf".into(),
            repository: "https://example.invalid/esp-idf".into(),
            revision: "aa".into(),
            artifacts: vec![],
        }];
        let fs = Memory::new();
        let (a, b) = (Path::new("/tree/a"), Path::new("/tree/b"));
        fs.put(&a.join("main/main.c"), b"a").unwrap();
        fs.put(&b.join("CMakeLists.txt"), b"b").unwrap();
        let shared = [PathBuf::from("../a/main/main.c")];
        let own = project_recipe(&fs, &pins, b, &[], None).unwrap();
        let with = project_recipe(&fs, &pins, b, &shared, None).unwrap();
        assert_ne!(own, with, "the shared file is part of the recipe");
        fs.put(&a.join("main/main.c"), b"changed").unwrap();
        assert_ne!(project_recipe(&fs, &pins, b, &shared, None).unwrap(), with);
        let missing = [PathBuf::from("../a/main/gone.c")];
        assert!(
            project_recipe(&fs, &pins, b, &missing, None)
                .unwrap_err()
                .to_string()
                .contains("shared file")
        );
    }

    #[test]
    fn only_differing_archives_named_like_pins_are_unpinned() {
        let fs = Memory::new();
        let tree = Path::new("/cache/tree");
        fs.put(&tree.join("chip-a/libphy.a"), b"pinned").unwrap();
        fs.put(&tree.join("chip-a/libbtbb.a"), b"other").unwrap();
        fs.put(&tree.join("chip-b/libphy.a"), b"another chip")
            .unwrap();
        fs.put(&tree.join("libmain.a"), b"local").unwrap();
        fs.put(&tree.join("chip-a-bt-lib/libble_app.a"), b"substituted")
            .unwrap();
        let digest = |bytes: &[u8]| oer_tools_os_durable::sha256_bytes(bytes);
        let pins = [GitPin {
            id: "esp-phy-lib".into(),
            repository: String::new(),
            revision: String::new(),
            artifacts: vec![
                ("chip-a/libphy.a".into(), digest(b"pinned")),
                ("chip-a/libbtbb.a".into(), digest(b"pinned")),
                // A pin without a directory matches by file name.
                ("libble_app.a".into(), digest(b"pinned")),
            ],
        }];
        let map = format!(
            "LOAD {0}/chip-a/libphy.a\n {0}/chip-a/libbtbb.a(x.o)\n{0}/chip-b/libphy.a\n\
             {0}/libmain.a\n{0}/chip-a-bt-lib/libble_app.a\n",
            tree.display()
        );
        let unpinned = unpinned_archives(&fs, &map, tree, &pins).unwrap();
        assert_eq!(
            unpinned,
            [
                format!("{}/chip-a-bt-lib/libble_app.a", tree.display()),
                format!("{}/chip-a/libbtbb.a", tree.display()),
            ]
        );
    }
}
