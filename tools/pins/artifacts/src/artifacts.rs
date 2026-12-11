//! The pinned vendor artifacts of a chip: its `artifacts.toml`, the
//! host-wide store and fetching into it.
//!
//! The chip's tracked `artifacts.toml` is the only pin. Git artifacts come
//! from the upstream repository at the pinned revision, release members from
//! the pinned release asset; every file is verified against its SHA-256
//! before it enters `target/vendor/<source>/<revision>/<path>`. Firmware
//! outputs are built from their tracked recipe: neither fetched nor hashed. Downloads use `curl` and release members `tar`.
//!
//! Pinned artifacts are immutable and verified, so every checkout of the host
//! shares one store ([`store`]): each checkout's `target/vendor` is a link
//! to it, and a new checkout or worktree finds everything another one fetched.
//! A checkout's former `target/vendor` directory is merged into the store.
//!
//! `cargo pins fetch` and the vendor checks read the pins here.
//! [`project::Project`] names the fixed files of a chip's verification
//! project (its shards, provenance registry and scenarios).
use crate::{
    Artifact, CACHE, FetchedSource, Manifest, Origin, Source, SourceKind, cache_directory,
};
use oer_tools_os_durable::{FileSystem, Host, Kind};
use oer_tools_os_process::{Parent, Program, owned::Child};
use std::path::{Path, PathBuf};

pub mod project;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Overrides the host-wide store of fetched artifacts.
pub const STORE_ENV: &str = "OER_VENDOR_CACHE";

/// The host-wide store of fetched artifacts, which every checkout, source
/// snapshot and image build shares: `$OER_VENDOR_CACHE`, else
/// `open-esp-radio/vendor` in the user's cache directory.
pub fn store() -> Result<PathBuf> {
    oer_tools_os_durable::xdg::overridable(
        STORE_ENV,
        oer_tools_os_durable::xdg::Base::Cache,
        "vendor",
    )
}

/// Makes `root`'s `target/vendor` a link to `store`, merging a former
/// directory's artifacts into the store first.
pub fn link_store(root: &Path, store: &Path) -> Result<()> {
    link_store_in(&Host, root, store)
}

/// [`link_store`] in `fs`.
fn link_store_in(fs: &dyn FileSystem, root: &Path, store: &Path) -> Result<()> {
    create_directories(fs, store)?;
    let link = root.join(CACHE);
    match fs.symlink_metadata(&link) {
        Ok(metadata) if metadata.kind == Kind::Link => {
            if fs.read_link(&link)? == store {
                return Ok(());
            }
            fs.remove_file(&link)?;
        }
        Ok(metadata) if metadata.kind == Kind::Directory => {
            merge_into(fs, &link, store)?;
            fs.remove_dir_all(&link)?;
        }
        Ok(_) => fs.remove_file(&link)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if let Some(parent) = link.parent() {
        create_directories(fs, parent)?;
    }
    fs.create_symlink(store, &link)?;
    Ok(())
}

/// `directory` and every missing ancestor in `fs`, as `create_dir_all`
/// makes them: nothing is synced.
fn create_directories(fs: &dyn FileSystem, directory: &Path) -> Result<()> {
    oer_tools_os_durable::create_directories(
        fs,
        directory,
        oer_tools_os_durable::jsonl::Durability::Cached,
    )?;
    Ok(())
}

/// Moves every entry of `from` that `into` lacks; artifacts are keyed by
/// source and revision and verified on use, so an existing entry wins.
fn merge_into(fs: &dyn FileSystem, from: &Path, into: &Path) -> Result<()> {
    for name in fs.read_dir(from)? {
        let entry = from.join(&name);
        let target = into.join(&name);
        let directory = fs.symlink_metadata(&entry)?.kind == Kind::Directory;
        if directory && matches!(fs.kind(&target), Ok(Some(Kind::Directory))) {
            merge_into(fs, &entry, &target)?;
        } else if fs.symlink_metadata(&target).is_err() {
            fs.rename(&entry, &target)?;
        }
    }
    Ok(())
}

/// The verified file of the fetched artifact `id` of `chip` in the
/// host-wide [`store`]: when it is missing or differs from its pin (a fetch
/// that failed or was cut short), an error naming the pin and the
/// `cargo pins fetch` that writes it again.
pub fn fetched(root: &Path, chip: &str, id: &str) -> Result<PathBuf> {
    let manifest = Manifest::load(root, chip)?;
    let artifact = manifest.artifact(id)?;
    let Origin::Fetched {
        source,
        sha256: pin,
    } = &artifact.origin
    else {
        return Err(format!("`{id}` is a firmware build output, not a fetched artifact").into());
    };
    let path = cache_directory(&store()?, source)?.join(&artifact.path);
    fetched_as_pinned(&Host, path, chip, id, pin)
}

/// `path` in `fs`, the fetched artifact `id` of `chip`, when its SHA-256 is
/// `pin`; otherwise the refusal naming the fetch that writes it again.
fn fetched_as_pinned(
    fs: &dyn FileSystem,
    path: PathBuf,
    chip: &str,
    id: &str,
    pin: &str,
) -> Result<PathBuf> {
    if !crate::is_file(fs, &path) {
        return Err(format!(
            "the pinned `{id}` artifact {} is missing: run `cargo pins fetch --chip {chip} {id}`",
            path.display()
        )
        .into());
    }
    if !verified_in(fs, &path, pin)? {
        return Err(format!(
            "{} differs from its pin {pin}: run `cargo pins fetch --chip {chip} {id}` again",
            path.display()
        )
        .into());
    }
    Ok(path)
}

/// Whether `path` is a file whose SHA-256 is `expected`.
pub fn verified(path: &Path, expected: &str) -> Result<bool> {
    verified_in(&Host, path, expected)
}

/// [`verified`] in `fs`.
fn verified_in(fs: &dyn FileSystem, path: &Path, expected: &str) -> Result<bool> {
    Ok(crate::is_file(fs, path) && oer_tools_os_durable::sha256_file(fs, path)? == expected)
}

/// `https://github.com/<owner>/<repo>` as `<owner>/<repo>`.
fn github(repository: &str) -> Result<&str> {
    repository
        .strip_prefix("https://github.com/")
        .map(|r| r.trim_end_matches('/'))
        .ok_or_else(|| format!("unsupported repository {repository}").into())
}

/// Download `url` into `destination`, written plainly; `curl` starts under
/// `parent`. A download that fails or is cut short leaves a file its pin
/// refuses on use, which the next fetch writes again.
pub(crate) fn download(parent: Parent, url: &str, destination: &Path) -> Result<()> {
    if let Some(directory) = destination.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
    }
    let mut curl = Program::new("curl");
    curl.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--output",
    ])
    .arg(destination)
    .arg(url);
    if !Child::spawn(parent, &mut curl)?.wait()?.success() {
        return Err(format!("download failed: {url}").into());
    }
    Ok(())
}

/// The artifact of `source` pinned as `pin`, fetched into the checkout's
/// cache unless it already lies there as pinned in `fs`; `curl` and `tar`
/// start under `parent` and write the host's files.
fn fetch(
    parent: Parent,
    fs: &dyn FileSystem,
    root: &Path,
    artifact: &Artifact,
    source: &FetchedSource,
    pin: &str,
) -> Result<PathBuf> {
    let directory = cache_directory(&root.join(CACHE), source)?;
    let destination = directory.join(&artifact.path);
    if verified_in(fs, &destination, pin)? {
        return Ok(destination);
    }
    let repository = source
        .repository
        .as_deref()
        .ok_or_else(|| format!("{} lacks `repository`", source.id))?;
    let revision = source.revision.as_deref().unwrap_or_default();
    match source.kind {
        SourceKind::Git => download(
            parent,
            &format!(
                "https://raw.githubusercontent.com/{}/{revision}/{}",
                github(repository)?,
                artifact.path
            ),
            &destination,
        )?,
        SourceKind::Release => {
            let asset = source
                .asset
                .as_deref()
                .ok_or_else(|| format!("{} lacks `asset`", source.id))?;
            let tarball = directory.join(asset);
            let expected = source
                .sha256
                .as_deref()
                .ok_or_else(|| format!("{} lacks `sha256`", source.id))?;
            if !verified_in(fs, &tarball, expected)? {
                download(
                    parent,
                    &format!("{repository}/releases/download/{revision}/{asset}"),
                    &tarball,
                )?;
                let actual = oer_tools_os_durable::sha256_file(fs, &tarball)?;
                if actual != expected {
                    return Err(format!("{asset}: sha256 {actual}, pinned {expected}").into());
                }
            }
            let mut tar = Program::new("tar");
            tar.arg("-xzf")
                .arg(&tarball)
                .arg("-C")
                .arg(&directory)
                .arg(&artifact.path);
            let status = Child::spawn(parent, &mut tar)?.wait()?;
            if !status.success() {
                return Err(format!("{asset} lacks member {}", artifact.path).into());
            }
        }
    }
    let actual = oer_tools_os_durable::sha256_file(fs, &destination)?;
    if actual != pin {
        return Err(format!("{}: fetched sha256 {actual}, pinned {pin}", artifact.id).into());
    }
    Ok(destination)
}

/// One pinned artifact at its cache or firmware build path.
#[derive(Debug)]
pub struct Pinned {
    pub id: String,
    /// The artifact's source id.
    pub source: String,
    pub path: PathBuf,
    /// Built from a tracked firmware recipe rather than fetched from a
    /// vendor source.
    pub firmware: bool,
    /// The ISA string its record reads it by when it declares no
    /// architecture ([`crate::Artifact::isa`]).
    pub isa: Option<String>,
}

/// The one ISA string the records of `pinned` read an artifact that
/// declares no architecture by: none when no record names one.
///
/// # Errors
///
/// Two records name different strings: a run reads every such input by
/// one set.
pub fn undeclared_isa<'p>(pinned: impl IntoIterator<Item = &'p Pinned>) -> Result<Option<&'p str>> {
    let mut found: Option<(&str, &str)> = None;
    for pin in pinned {
        let Some(isa) = pin.isa.as_deref() else {
            continue;
        };
        match found {
            Some((_, first)) if first == isa => {}
            Some((id, first)) => {
                return Err(format!(
                    "{id} is read as {first} and {} as {isa}: a run reads every input that declares no architecture by one set",
                    pin.id
                )
                .into());
            }
            None => found = Some((&pin.id, isa)),
        }
    }
    Ok(found.map(|(_, isa)| isa))
}

/// Every pinned artifact of `chip` at its verified path; fails when one is
/// missing or differs, naming `cargo pins fetch` for fetched ones.
/// Firmware outputs are skipped when unbuilt: they are not vendor sources.
pub fn pinned(root: &Path, chip: &str) -> Result<Vec<Pinned>> {
    let resolved = resolve(root, chip)?;
    match resolved.unfetched.first() {
        None => Ok(resolved.pinned),
        Some(id) => Err(format!(
            "{id} is not fetched as pinned; run `cargo pins fetch --chip {chip}`"
        )
        .into()),
    }
}

/// The pinned firmware outputs of `chip` not built in this checkout, by
/// artifact id: [`pinned`] skips them.
pub fn unbuilt_firmware(root: &Path, chip: &str) -> Result<Vec<String>> {
    Ok(resolve(root, chip)?.unbuilt)
}

/// Fetches every pinned vendor artifact of `chip` into the shared store,
/// leaving firmware outputs alone; fails when one cannot be fetched as pinned.
/// The downloads start under `parent`.
pub fn fetch_vendor_sources(parent: Parent, root: &Path, chip: &str) -> Result<()> {
    link_store(root, &store()?)?;
    let manifest = Manifest::load(root, chip)?;
    let mut failures = vec![];
    for artifact in &manifest.artifact {
        let Origin::Fetched { source, sha256 } = &artifact.origin else {
            continue;
        };
        if let Err(error) = fetch(parent, &Host, root, artifact, source, sha256) {
            failures.push(format!("{}: {error}", artifact.id));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "vendor artifacts of {chip} could not be fetched: {}",
            failures.join("; ")
        )
        .into())
    }
}

/// The pinned fetched artifact `id` of `chip`, its pins read in `fs`,
/// downloaded into the store first when it is missing or differs from its
/// pin; the download starts under `parent`.
pub fn ensure(
    parent: Parent,
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    id: &str,
) -> Result<PathBuf> {
    ensure_with_inputs(
        parent,
        fs,
        root,
        chip,
        id,
        &mut oer_tools_os_durable::inputs::Inputs::default(),
    )
}

/// Resolve the artifact while recording the pins used by the caller's analysis.
pub fn ensure_with_inputs(
    parent: Parent,
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    id: &str,
    inputs: &mut oer_tools_os_durable::inputs::Inputs,
) -> Result<PathBuf> {
    link_store_in(fs, root, &store()?)?;
    let manifest = Manifest::load_in(fs, root, chip, inputs)?;
    let artifact = manifest.artifact(id)?;
    let Origin::Fetched { source, sha256 } = &artifact.origin else {
        return Err(format!("`{id}` is a firmware build output, not a fetched artifact").into());
    };
    fetch(parent, fs, root, artifact, source, sha256)
}

/// The firmware catalog images whose outputs `chip` pins, in pin order:
/// what `cargo fw idf build` builds before a scenario links them.
pub fn firmware_images(root: &Path, chip: &str) -> Result<Vec<String>> {
    Ok(images(Manifest::load(root, chip)?))
}

fn images(manifest: Manifest) -> Vec<String> {
    manifest
        .source
        .into_iter()
        .filter_map(|source| match source {
            Source::Firmware(source) => Some(source.image),
            Source::Fetched(_) => None,
        })
        .collect()
}

/// The fetched vendor artifacts of `chip` that are missing or differ from
/// their pin; empty when every citation can be checked.
pub fn unfetched(root: &Path, chip: &str) -> Result<Vec<String>> {
    Ok(resolve(root, chip)?.unfetched)
}

struct Resolved {
    pinned: Vec<Pinned>,
    unfetched: Vec<String>,
    /// Firmware outputs not built in this checkout, by artifact id.
    unbuilt: Vec<String>,
}

fn resolve(root: &Path, chip: &str) -> Result<Resolved> {
    resolve_manifest(&Host, root, &Manifest::load(root, chip)?)
}

fn resolve_manifest(fs: &dyn FileSystem, root: &Path, manifest: &Manifest) -> Result<Resolved> {
    let mut resolved = Resolved {
        pinned: vec![],
        unfetched: vec![],
        unbuilt: vec![],
    };
    for artifact in &manifest.artifact {
        let path = manifest.location(root, artifact)?;
        let firmware = match &artifact.origin {
            Origin::Firmware(_) => {
                if !crate::is_file(fs, &path) {
                    resolved.unbuilt.push(artifact.id.clone());
                    continue;
                }
                true
            }
            Origin::Fetched { sha256, .. } => {
                if !verified_in(fs, &path, sha256)? {
                    resolved.unfetched.push(artifact.id.clone());
                    continue;
                }
                false
            }
        };
        resolved.pinned.push(Pinned {
            id: artifact.id.clone(),
            source: artifact.source().to_owned(),
            path,
            firmware,
            isa: artifact.isa.clone(),
        });
    }
    Ok(resolved)
}

/// Fetch and verify every artifact of `chip`; report firmware outputs that
/// are not built. Fails when any fetched artifact is not available as pinned.
/// The downloads start under `parent`.
pub fn run(parent: Parent, root: &Path, chip: &str, only: &[String]) -> Result<()> {
    link_store(root, &store()?)?;
    let manifest = Manifest::load(root, chip)?;
    let artifacts = selected(manifest.artifact.clone(), only)?;
    let mut failures = vec![];
    for artifact in &artifacts {
        let result = match &artifact.origin {
            Origin::Firmware(source) => {
                let path = manifest.location(root, artifact)?;
                if !path.is_file() {
                    // Firmware outputs are optional here: a host builds them
                    // when a scenario needs them.
                    println!(
                        "{:<16} skipped: not built; run `cargo fw idf build {}`",
                        artifact.id, source.image
                    );
                    continue;
                }
                Ok(path)
            }
            Origin::Fetched { source, sha256 } => {
                fetch(parent, &Host, root, artifact, source, sha256)
            }
        };
        match result {
            Ok(path) => println!("{:<16} {}", artifact.id, path.display()),
            Err(error) => {
                println!("{:<16} ERROR {error}", artifact.id);
                failures.push(artifact.id.clone());
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!("unavailable artifacts: {}", failures.join(", ")).into())
    }
}

/// The artifacts `only` names, or all when it names none; an id the
/// manifest lacks is an error.
fn selected(artifacts: Vec<Artifact>, only: &[String]) -> Result<Vec<Artifact>> {
    if let Some(unknown) = only
        .iter()
        .find(|id| !artifacts.iter().any(|artifact| &artifact.id == *id))
    {
        return Err(format!("no artifact `{unknown}` in artifacts.toml").into());
    }
    Ok(artifacts
        .into_iter()
        .filter(|artifact| only.is_empty() || only.contains(&artifact.id))
        .collect())
}

/// The repository's root in a test's file system.
#[cfg(test)]
pub(crate) const ROOT: &str = "/repository";

/// A repository at [`ROOT`] holding the tracked chip files and the pins of
/// the chips with them.
#[cfg(test)]
pub(crate) fn repository() -> oer_tools_os_durable::Memory {
    let fs = oer_tools_os_durable::Memory::new();
    for (path, text) in oer_chips_family_facts::tracked::FILES
        .iter()
        .copied()
        .chain([
            (
                "chips/esp32c5/vendor/artifacts.toml",
                include_str!("../../../../chips/esp32c5/vendor/artifacts.toml"),
            ),
            (
                "chips/esp32s31/vendor/artifacts.toml",
                include_str!("../../../../chips/esp32s31/vendor/artifacts.toml"),
            ),
            (
                "chips/esp32s31/vendor/facts/provenance.toml",
                include_str!("../../../../chips/esp32s31/vendor/facts/provenance.toml"),
            ),
            (
                "chips/esp32s31/facts/partitions/applications.csv",
                include_str!("../../../../chips/esp32s31/facts/partitions/applications.csv"),
            ),
        ])
    {
        fs.put(&Path::new(ROOT).join(path), text.as_bytes())
            .unwrap();
    }
    fs
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

    #[test]
    fn a_missing_or_cut_artifact_is_refused_naming_the_fetch_that_writes_it_again() {
        let fs = Memory::new();
        let path = Path::new("/store/s/libphy.a");
        let bytes = b"the pinned bytes";
        let pin = oer_tools_os_durable::sha256_bytes(bytes);
        let refusal = |fs: &Memory| {
            fetched_as_pinned(fs, path.to_owned(), "esp32s31", "libphy", &pin)
                .unwrap_err()
                .to_string()
        };
        let missing = refusal(&fs);
        assert!(
            missing.contains("is missing: run `cargo pins fetch --chip esp32s31 libphy`"),
            "{missing}"
        );
        // A download cut short leaves the first bytes; the refusal names the
        // pin and the fetch to run again.
        fs.put(path, &bytes[..4]).unwrap();
        let cut = refusal(&fs);
        assert!(
            cut.ends_with(&format!(
                "differs from its pin {pin}: run `cargo pins fetch --chip esp32s31 libphy` again"
            )),
            "{cut}"
        );
        // The fetch that writes it again makes it the pinned file.
        fs.put(path, bytes).unwrap();
        assert_eq!(
            fetched_as_pinned(&fs, path.to_owned(), "esp32s31", "libphy", &pin).unwrap(),
            path
        );
    }

    #[test]
    fn a_run_reads_its_undeclared_inputs_by_their_records_one_set() {
        let pin = |id: &str, isa: Option<&str>| Pinned {
            id: id.to_owned(),
            source: "s".to_owned(),
            path: PathBuf::from(id),
            firmware: false,
            isa: isa.map(str::to_owned),
        };
        let none = [pin("rom", None), pin("pp", None)];
        assert_eq!(undeclared_isa(&none).unwrap(), None);
        let one = [
            pin("rom", None),
            pin("phy", Some("rv32imc")),
            pin("rf", Some("rv32imc")),
        ];
        assert_eq!(undeclared_isa(&one).unwrap(), Some("rv32imc"));
        let two = [pin("phy", Some("rv32imc")), pin("bt", Some("rv32imac"))];
        let error = undeclared_isa(&two).unwrap_err().to_string();
        assert!(
            error.contains("phy is read as rv32imc and bt as rv32imac"),
            "{error}"
        );
    }

    #[test]
    fn an_artifact_selection_keeps_only_the_named_artifacts() {
        let artifact = |id: &str| Artifact {
            id: id.to_owned(),
            path: "p".to_owned(),
            origin: Origin::Fetched {
                source: FetchedSource {
                    id: "s".to_owned(),
                    kind: SourceKind::Git,
                    repository: None,
                    revision: None,
                    asset: None,
                    sha256: None,
                },
                sha256: "h".to_owned(),
            },
            isa: None,
        };
        let all = || vec![artifact("rom"), artifact("phy")];
        assert_eq!(selected(all(), &[]).unwrap().len(), 2);
        let rom = selected(all(), &["rom".to_owned()]).unwrap();
        assert_eq!(
            rom.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["rom"]
        );
        assert!(selected(all(), &["missing".to_owned()]).is_err());
    }

    #[test]
    fn tracked_manifests_parse_with_complete_sources() {
        for (chip, text) in [
            (
                "esp32c5",
                include_str!("../../../../chips/esp32c5/vendor/artifacts.toml"),
            ),
            (
                "esp32s31",
                include_str!("../../../../chips/esp32s31/vendor/artifacts.toml"),
            ),
        ] {
            let manifest = Manifest::parse(text).unwrap();
            assert!(manifest.artifact("libphy").is_ok(), "{chip}");
            for source in &manifest.source {
                if let Source::Fetched(source) = source {
                    github(source.repository.as_deref().unwrap()).unwrap();
                    assert!(source.revision.is_some());
                }
            }
        }
    }

    #[test]
    fn artifacts_must_name_declared_sources() {
        let error = Manifest::parse(
            "schema = 1\nsource = []\n[[artifact]]\nid = \"a\"\nsource = \"b\"\npath = \"c\"\nsha256 = \"d\"\n",
        )
        .unwrap_err();
        assert!(error.to_string().contains("unknown source"));
        assert!(Manifest::parse("schema = 2\nsource = []\nartifact = []\n").is_err());
        assert!(Manifest::parse("schema = 1\nsource = []\nartifact = []\nextra = 1\n").is_err());
    }

    #[test]
    fn unfetched_names_missing_vendor_artifacts_in_the_source_keyed_cache() {
        let fs = Memory::new();
        let root = Path::new("/checkout");
        fs.put(&root.join(CACHE).join("vendor/0123/lib.a"), b"pinned")
            .unwrap();
        let manifest = format!(
            "schema = 1\n\
             [[source]]\nid = \"vendor\"\nkind = \"git\"\n\
             repository = \"https://github.com/o/r\"\nrevision = \"0123\"\n\
             [[source]]\nid = \"build\"\nkind = \"firmware\"\nimage = \"img\"\n\
             [[artifact]]\nid = \"fetched\"\nsource = \"vendor\"\npath = \"lib.a\"\nsha256 = \"{}\"\n\
             [[artifact]]\nid = \"missing\"\nsource = \"vendor\"\npath = \"other.a\"\nsha256 = \"00\"\n\
             [[artifact]]\nid = \"unbuilt\"\nsource = \"build\"\npath = \"out.elf\"\n",
            oer_tools_os_durable::sha256_bytes(b"pinned")
        );
        let manifest = Manifest::parse(&manifest).unwrap();
        let unbuilt = manifest.artifact("unbuilt").unwrap();
        assert_eq!(
            manifest.location(root, unbuilt).unwrap(),
            root.join("out.elf")
        );
        let resolved = resolve_manifest(&fs, root, &manifest).unwrap();
        assert_eq!(resolved.unfetched, ["missing"]);
        let pinned: Vec<_> = resolved.pinned.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(pinned, ["fetched"]);
    }

    #[test]
    fn the_firmware_images_are_those_of_firmware_sources_in_pin_order() {
        let manifest = Manifest::parse(
            "schema = 1\nartifact = []\n\
             [[source]]\nid = \"b\"\nkind = \"firmware\"\nimage = \"second\"\n\
             [[source]]\nid = \"vendor\"\nkind = \"git\"\n\
             repository = \"https://github.com/o/r\"\nrevision = \"0123\"\n\
             [[source]]\nid = \"a\"\nkind = \"firmware\"\nimage = \"first\"\n",
        )
        .unwrap();
        assert_eq!(images(manifest), ["second", "first"]);
    }

    #[test]
    fn an_unbuilt_firmware_output_is_listed_and_a_built_one_pinned() {
        let fs = Memory::new();
        let root = Path::new("/checkout");
        let manifest = Manifest::parse(
            "schema = 1\n\
             [[source]]\nid = \"reference\"\nkind = \"firmware\"\nimage = \"reference\"\n\
             [[artifact]]\nid = \"image\"\nsource = \"reference\"\npath = \"out/image.elf\"\n\
             [[artifact]]\nid = \"hal\"\nsource = \"reference\"\npath = \"out/libhal.a\"\n",
        )
        .unwrap();
        fs.put(&root.join("out/image.elf"), b"elf").unwrap();
        let resolved = resolve_manifest(&fs, root, &manifest).unwrap();
        assert_eq!(
            resolved
                .pinned
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["image"]
        );
        assert_eq!(resolved.unbuilt, ["hal"]);
    }

    #[test]
    fn a_checkout_links_the_shared_store_and_merges_its_former_cache() {
        let fs = Memory::new();
        let checkout = Path::new("/work/checkout");
        let store = Path::new("/work/store");
        let cache = checkout.join(CACHE);
        fs.put(&cache.join("idf/abc/lib.a"), b"lib").unwrap();
        fs.put(&store.join("idf/abc/rom.elf"), b"rom").unwrap();
        link_store_in(&fs, checkout, store).unwrap();
        assert_eq!(fs.read_link(&cache).unwrap(), store);
        assert_eq!(fs.read(&cache.join("idf/abc/lib.a")).unwrap(), b"lib");
        assert_eq!(fs.read(&cache.join("idf/abc/rom.elf")).unwrap(), b"rom");
        // A second checkout finds what the first fetched, and relinking is idempotent.
        let other = Path::new("/work/other");
        link_store_in(&fs, other, store).unwrap();
        link_store_in(&fs, other, store).unwrap();
        assert_eq!(
            fs.read(&other.join(CACHE).join("idf/abc/lib.a")).unwrap(),
            b"lib"
        );
    }
}
