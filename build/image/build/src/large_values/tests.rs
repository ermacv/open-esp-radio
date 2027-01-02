use super::*;
use std::{cell::RefCell, time::Duration};

/// A file of a [`View`]: which file it is, when it was written and its bytes.
#[derive(Clone)]
struct Entry {
    identity: Identity,
    modified: SystemTime,
    bytes: Vec<u8>,
}

/// Cargo's caches as values: files by path, the directories, and the next
/// inode a new file takes.
#[derive(Default)]
struct View {
    files: RefCell<BTreeMap<PathBuf, Entry>>,
    directories: RefCell<BTreeSet<PathBuf>>,
    inodes: RefCell<u64>,
}

/// The time `second` seconds after the epoch.
fn at(second: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(second)
}

impl View {
    /// A new file `path` holding `bytes`, written at `second`.
    fn file(&self, path: &Path, bytes: &[u8], second: u64) {
        let mut inodes = self.inodes.borrow_mut();
        *inodes += 1;
        let entry = Entry {
            identity: Identity {
                device: 1,
                inode: *inodes,
            },
            modified: at(second),
            bytes: bytes.to_vec(),
        };
        self.files.borrow_mut().insert(path.to_owned(), entry);
    }

    /// `path` as a hard link of the file `target`, in place of what it was.
    fn link(&self, path: &Path, target: &Path) {
        let entry = self.files.borrow()[target].clone();
        self.files.borrow_mut().insert(path.to_owned(), entry);
    }

    /// `path` as a copy of `source` written at `second` (a new file).
    fn copy(&self, path: &Path, source: &Path, second: u64) {
        let bytes = self.files.borrow()[source].bytes.clone();
        self.file(path, &bytes, second);
    }

    fn touch(&self, path: &Path, second: u64) {
        if let Some(entry) = self.files.borrow_mut().get_mut(path) {
            entry.modified = at(second);
        }
    }

    fn remove(&self, path: &Path) {
        self.files.borrow_mut().remove(path);
    }

    fn directory(&self, path: &Path) {
        self.directories.borrow_mut().insert(path.to_owned());
    }

    fn holds_directory(&self, path: &Path) -> bool {
        self.directories.borrow().contains(path)
    }

    fn entry(&self, path: &Path) -> Result<Entry> {
        self.files
            .borrow()
            .get(path)
            .cloned()
            .ok_or_else(|| format!("{}: not found", path.display()).into())
    }
}

impl Cache for View {
    fn identity(&self, path: &Path) -> Result<Identity> {
        Ok(self.entry(path)?.identity)
    }

    fn modified(&self, path: &Path) -> Result<SystemTime> {
        Ok(self.entry(path)?.modified)
    }

    fn digest(&self, path: &Path) -> Result<String> {
        Ok(oer_host_os_files::sha256_bytes(&self.entry(path)?.bytes))
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>> {
        Ok(self.entry(path)?.bytes)
    }

    fn entries(&self, directory: &Path) -> Result<Vec<PathBuf>> {
        let files = self.files.borrow();
        let directories = self.directories.borrow();
        let held: BTreeSet<PathBuf> = files
            .keys()
            .chain(directories.iter())
            .flat_map(|path| path.ancestors())
            .filter(|path| path.parent() == Some(directory))
            .map(Path::to_owned)
            .collect();
        if held.is_empty() && !directories.contains(directory) {
            return Err(format!("{}: not found", directory.display()).into());
        }
        Ok(held.into_iter().collect())
    }

    fn canonical(&self, path: &Path) -> Result<PathBuf> {
        self.entry(path)?;
        Ok(path.to_owned())
    }

    fn remove_directory(&self, path: &Path) -> Result<()> {
        if !self.directories.borrow_mut().remove(path) {
            return Err(format!("{}: not found", path.display()).into());
        }
        Ok(())
    }
}

/// A collector of the one workspace package `fixture` (manifest
/// `manifest`), whose outputs are uplifted into `release` from
/// `intermediates`.
fn collector(manifest: &Path, release: &Path, intermediates: &Path) -> Collector {
    Collector {
        packages: [(
            "fixture".into(),
            Package {
                id: "fixture".into(),
                name: "fixture".into(),
                manifest_path: manifest.to_owned(),
            },
        )]
        .into(),
        release: release.into(),
        intermediates: intermediates.into(),
        driver_id: "current".into(),
        limit: 4096,
    }
}

/// The compiler facts of the unit `hash` of `manifest`, for an executable
/// of digest `binary`.
fn facts(manifest: &Path, hash: &str, binary: Option<String>, records: Value) -> Value {
    let mut facts = serde_json::json!({"driver_id":"current","manifest":manifest,
        "metadata_hash":hash,"max_move_bytes":4096,"records":records});
    if let Some(binary) = binary {
        facts["binary_sha256"] = binary.into();
    }
    facts
}

/// The taken sidecar of `name` naming the crate hash `crate_hash`, as the
/// wrapper writes it.
fn sidecar(name: &str, crate_hash: &str) -> Vec<u8> {
    serde_json::to_vec(&oer_build_image_taken::Sidecar {
        crate_hash: Some(crate_hash.into()),
        metadata_hash: "m".into(),
        driver_id: "current".into(),
        taken: oer_build_image_taken::Taken {
            crate_name: name.into(),
            ..oer_build_image_taken::Taken::default()
        },
    })
    .unwrap()
}

/// The directory of the outputs of the unit `hash` of `package`, as Cargo
/// lays a unit out below `intermediates`.
fn out(intermediates: &Path, package: &str, hash: &str) -> PathBuf {
    unit(intermediates, package, hash).join("out")
}

/// The directory of the unit `hash` of `package` below `intermediates`.
fn unit(intermediates: &Path, package: &str, hash: &str) -> PathBuf {
    intermediates.join("build").join(package).join(hash)
}

/// The taken sidecar of the unit whose output's stem is `stem`, of the crate
/// `name`, whose crate hash is its name.
fn taken(view: &View, stem: &Path, name: &str, second: u64) {
    view.file(
        &oer_build_image_taken::sidecar_path(stem),
        &sidecar(name, name),
        second,
    );
}

/// The list of the link of the binary whose output's stem is `binary`: its
/// own sidecar and that of each `(name, stem)` of `crates`, whose crate hash
/// is its name.
fn link_list(view: &View, binary: &Path, crates: &[(&str, &Path)]) {
    use oer_build_image_taken::{Linked, List, Source};
    let mut listed = Vec::from([Linked {
        name: binary.file_name().unwrap().to_str().unwrap().into(),
        hash: None,
        source: Source::Sidecar {
            path: oer_build_image_taken::sidecar_path(binary),
        },
    }]);
    for (name, stem) in crates {
        listed.push(Linked {
            name: (*name).into(),
            hash: Some((*name).into()),
            source: Source::Sidecar {
                path: oer_build_image_taken::sidecar_path(stem),
            },
        });
    }
    let list = List {
        driver_id: "current".into(),
        crates: listed,
    };
    view.file(
        &oer_build_image_stack::taken::list_path(binary),
        &serde_json::to_vec(&list).unwrap(),
        0,
    );
}

#[test]
fn only_the_missing_package_is_invalidated() {
    let view = View::default();
    let release = Path::new("/cache/firmware");
    let units = [
        ("fixture", "0123456789abcdef"),
        ("fixture", "1111111111111111"),
        ("fixture-other", "0123456789abcdef"),
        ("external", "0123456789abcdef"),
    ]
    .map(|(package, hash)| unit(release, package, hash).join("fingerprint"));
    for fingerprint in &units {
        view.directory(fingerprint);
    }
    let collector = collector(&release.join("Cargo.toml"), release, release);
    collector
        .invalidate(
            &view,
            &[("fixture".into(), "0123456789abcdef".into())].into(),
        )
        .expect("invalidate one package");
    let [missing, others @ ..] = &units;
    assert!(!view.holds_directory(missing));
    assert!(others.iter().all(|other| view.holds_directory(other)));
    // A unit of no workspace package, or with no hash, is refused.
    assert!(
        collector
            .invalidate(&view, &[("other".into(), "0123456789abcdef".into())].into())
            .is_err()
    );
    assert!(
        collector
            .invalidate(&view, &[("fixture".into(), "short".into())].into())
            .is_err()
    );
}

#[test]
fn bin_reports_follow_the_elf_when_cargo_uplifts_a_cached_feature_variant() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/firmware");
    let binary = release.join("fixture");
    let collector = collector(manifest, release, release);
    for hash in ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"] {
        let hashed = out(release, "fixture", hash).join("fixture");
        view.file(&hashed, b"same-data", 1);
        let digest = view.digest(&hashed).unwrap();
        let facts = facts(manifest, hash, Some(digest), serde_json::json!([]));
        view.file(
            &out(release, "fixture", hash).join("fixture.large-values.json"),
            facts.to_string().as_bytes(),
            2,
        );
    }
    let artifact: Artifact = serde_json::from_value(serde_json::json!({"reason":"compiler-artifact", "package_id":"fixture", "target":{"name":"fixture","kind":["bin"]},"executable":binary})).expect("artifact");
    // Byte-identical variants: the uplift's file identity names its unit.
    for hash in ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"] {
        view.link(&binary, &out(release, "fixture", hash).join("fixture"));
        assert_eq!(
            collector
                .facts(&view, &artifact, manifest)
                .expect("matching facts")["metadata_hash"],
            hash
        );
    }
}

#[test]
fn a_primary_rlib_and_staticlib_uplift_needs_no_separate_rmeta() {
    let view = View::default();
    let release = Path::new("/release");
    let deps = out(release, "fixture", "0123456789abcdef");
    let manifest = release.join("Cargo.toml");
    view.file(&manifest, b"fixture", 0);
    for extension in ["rlib", "a"] {
        let hashed = deps.join(format!("libfixture-0123456789abcdef.{extension}"));
        view.file(&hashed, b"library", 1);
        view.link(&release.join(format!("libfixture.{extension}")), &hashed);
    }
    let facts = facts(&manifest, "0123456789abcdef", None, serde_json::json!([]));
    view.file(
        &deps.join("fixture-0123456789abcdef.large-values.json"),
        facts.to_string().as_bytes(),
        2,
    );
    let artifact:Artifact = serde_json::from_value(serde_json::json!({"reason":"compiler-artifact", "package_id":"fixture",
        "target":{"name":"fixture","kind":["rlib","staticlib"]},"filenames":[release.join("libfixture.rlib"),release.join("libfixture.a")]})).expect("artifact");
    let collector = collector(&manifest, release, release);
    assert_eq!(
        collector
            .facts(&view, &artifact, &manifest)
            .expect("uplifted facts"),
        facts
    );
}

#[test]
fn copied_uplifts_in_a_separate_build_directory_require_unique_matching_outputs() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/outputs/firmware");
    let intermediates = Path::new("/root/intermediates/firmware");
    let deps = out(intermediates, "fixture", "0123456789abcdef");
    let collector = collector(manifest, release, intermediates);
    for (name, kind, binary) in [
        ("fixture", "bin", true),
        ("libfixture.rlib", "rlib", false),
        ("libfixture.a", "staticlib", false),
    ] {
        let hashed_name = if binary {
            "fixture".into()
        } else {
            format!(
                "libfixture-0123456789abcdef.{}",
                kind.replace("staticlib", "a")
            )
        };
        let hashed = deps.join(hashed_name);
        view.file(&hashed, b"selected unit", 10);
        // The output's stem: a library's carries the hash, a binary's not.
        let stem = if binary {
            "fixture"
        } else {
            "fixture-0123456789abcdef"
        };
        let sidecar = deps.join(format!("{stem}{SUFFIX}"));
        let facts = facts(
            manifest,
            "0123456789abcdef",
            Some(view.digest(&hashed).unwrap()),
            serde_json::json!([]),
        );
        view.file(&sidecar, facts.to_string().as_bytes(), 11);
        taken(&view, &deps.join(stem), "fixture", 11);
        if binary {
            link_list(&view, &deps.join(stem), &[]);
        }
        // Cargo copies the unit across file systems after the facts.
        let uplift = release.join(name);
        view.copy(&uplift, &hashed, 12);
        let message = serde_json::json!({"reason":"compiler-artifact", "package_id":"fixture",
            "manifest_path":manifest,"target":{"name":"fixture","kind":[kind]},
            "filenames":[uplift],"executable":binary.then_some(&uplift)});
        let artifact: Artifact = serde_json::from_value(message.clone()).expect("Cargo artifact");
        assert_eq!(
            collector.artifact(&view, &artifact).expect("copied unit"),
            hashed
        );
        let (report, missing) = collector
            .collect(&view, message.to_string().as_bytes(), "runtime")
            .expect("collect copied output");
        assert!(missing.is_empty());
        assert_eq!(report.crates[0].status, "checked");
        assert_eq!(report.crates[0].facts.as_ref(), Some(&facts));

        // An ordinary rebuild after the facts makes them stale.
        view.touch(&hashed, 12);
        assert!(
            collector
                .facts(&view, &artifact, manifest)
                .unwrap_err()
                .to_string()
                .contains("compiler facts predate the artifact")
        );
        view.touch(&hashed, 10);

        view.remove(&sidecar);
        let (_, missing) = collector
            .collect(&view, message.to_string().as_bytes(), "runtime")
            .expect("record the exact missing unit");
        assert_eq!(
            missing,
            [("fixture".into(), "0123456789abcdef".into())].into()
        );
        let fingerprint = unit(intermediates, "fixture", "0123456789abcdef").join("fingerprint");
        view.directory(&fingerprint);
        collector
            .invalidate(&view, &missing)
            .expect("invalidate in build-dir");
        assert!(!view.holds_directory(&fingerprint));

        let other = out(intermediates, "fixture", "1111111111111111");
        let other_stem = other.join(stem.replace("0123456789abcdef", "1111111111111111"));
        let duplicate = other.join(
            hashed
                .file_name()
                .expect("name")
                .to_str()
                .expect("UTF-8")
                .replace("0123456789abcdef", "1111111111111111"),
        );
        view.copy(&duplicate, &hashed, 10);
        // A byte-equal unit this build's driver did not compile (it has no
        // taken sidecar of this driver) is not this build's.
        assert_eq!(
            collector
                .artifact(&view, &artifact)
                .expect("this build's unit"),
            hashed
        );
        // Two of this driver's stay ambiguous.
        taken(&view, &other_stem, "fixture", 11);
        assert!(
            collector
                .artifact(&view, &artifact)
                .unwrap_err()
                .to_string()
                .contains("ambiguous copied Cargo artifact")
        );
        view.remove(&duplicate);
        view.remove(&oer_build_image_taken::sidecar_path(&other_stem));
    }
}

/// The id of a package outside the workspace.
const EXTERNAL: &str = "registry+https://example.org/index#external@1.0.0";

/// A Cargo build's message for the library unit `hash` of `package`,
/// written below `directory`, and the `kind` of its target.
fn library(package: &str, manifest: &Path, directory: &Path, kind: &str, hash: &str) -> String {
    let name = package_name(package).unwrap_or(package);
    serde_json::json!({"reason":"compiler-artifact", "package_id":package,
        "manifest_path":manifest,"target":{"name":name,"kind":[kind]},
        "filenames":[out(directory, name, hash).join(format!("lib{name}-{hash}.rlib"))]})
    .to_string()
}

#[test]
fn only_the_workspace_s_target_units_are_checked_and_the_rest_are_named() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/cache/firmware");
    let host = Path::new("/root/cache/release");
    let collector = collector(manifest, release, release);
    let deps = out(release, "fixture", "0123456789abcdef");
    view.file(
        &deps.join("libfixture-0123456789abcdef.rlib"),
        b"library",
        1,
    );
    let records = serde_json::json!([{"bytes":8192,"instance":"external::generic::<[u8; 8192]>"}]);
    view.file(
        &deps.join("fixture-0123456789abcdef.large-values.json"),
        facts(manifest, "0123456789abcdef", None, records.clone())
            .to_string()
            .as_bytes(),
        2,
    );
    taken(&view, &deps.join("fixture-0123456789abcdef"), "fixture", 2);
    let external = out(release, "external", "2222222222222222");
    // A dependency has its taken facts, and no large values.
    view.file(
        &external.join("libexternal-2222222222222222.rlib"),
        b"dependency",
        1,
    );
    taken(
        &view,
        &external.join("external-2222222222222222"),
        "external",
        2,
    );
    let messages = [
        library("fixture", manifest, release, "lib", "0123456789abcdef"),
        // A dependency outside the workspace, though built for the target.
        library(EXTERNAL, manifest, release, "lib", "2222222222222222"),
        // A build script and a procedural macro of the workspace run on the
        // host, and a unit built for the host lies outside the target's
        // directories.
        library(
            "fixture",
            manifest,
            release,
            "custom-build",
            "3333333333333333",
        ),
        library(
            "fixture",
            manifest,
            release,
            "proc-macro",
            "4444444444444444",
        ),
        library("fixture", manifest, host, "lib", "5555555555555555"),
        serde_json::json!({"reason":"build-finished","success":true}).to_string(),
    ]
    .join("\n");
    let (report, missing) = collector
        .collect(&view, messages.as_bytes(), "runtime")
        .expect("collect");
    assert!(missing.is_empty());
    let statuses = report
        .crates
        .iter()
        .map(|coverage| (coverage.package_id.as_str(), coverage.status.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        [
            ("fixture", "checked"),
            ("fixture", "host (ordinary rustc)"),
            ("fixture", "host (ordinary rustc)"),
            ("fixture", "host (ordinary rustc)"),
            (EXTERNAL, "outside workspace"),
        ]
    );
    let checked = report
        .crates
        .iter()
        .find_map(|coverage| coverage.facts.as_ref())
        .expect("checked facts");
    assert_eq!(checked["records"], records);
    // A library links nothing: no link's fact.
    assert!(report.taken.is_empty());
    // A unit whose manifest is not its package's is refused.
    let other = Path::new("/root/other/Cargo.toml");
    view.file(other, b"other", 0);
    let foreign = library("fixture", other, release, "lib", "0123456789abcdef");
    assert!(
        collector
            .collect(&view, foreign.as_bytes(), "runtime")
            .is_err()
    );
}

#[test]
fn a_unit_with_stale_facts_is_rebuilt_once_and_then_checked() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/cache/firmware");
    let intermediates = Path::new("/root/intermediates/firmware");
    let collector = collector(manifest, release, intermediates);
    let deps = out(intermediates, "fixture", "0123456789abcdef");
    let unit_file = deps.join("libfixture-0123456789abcdef.rlib");
    let sidecar = deps.join("fixture-0123456789abcdef.large-values.json");
    let fingerprint = unit(intermediates, "fixture", "0123456789abcdef").join("fingerprint");
    let current = facts(manifest, "0123456789abcdef", None, serde_json::json!([]));
    // An ordinary rustc rebuild after a source change kept the unit's hash
    // and left the facts of the older source behind it.
    let stale = facts(
        manifest,
        "0123456789abcdef",
        None,
        serde_json::json!([{"bytes":8192}]),
    );
    view.file(&sidecar, stale.to_string().as_bytes(), 1);
    view.file(&unit_file, b"rebuilt", 2);
    view.directory(&fingerprint);
    let messages = library(
        "fixture",
        manifest,
        intermediates,
        "lib",
        "0123456789abcdef",
    );
    let mut runs = 0;
    let report = collector
        .repaired(&view, "runtime", || {
            runs += 1;
            if runs == 2 {
                // Cargo rebuilds the invalidated unit with the reporter.
                assert!(!view.holds_directory(&fingerprint));
                view.file(&unit_file, b"rebuilt", 3);
                view.file(&sidecar, current.to_string().as_bytes(), 4);
                taken(&view, &deps.join("fixture-0123456789abcdef"), "fixture", 4);
            }
            Ok(messages.clone().into_bytes())
        })
        .expect("repaired report");
    assert_eq!(runs, 2);
    assert_eq!(report.crates[0].status, "checked");
    assert_eq!(report.crates[0].facts.as_ref(), Some(&current));
    // Fresh facts need no second run.
    runs = 0;
    collector
        .repaired(&view, "runtime", || {
            runs += 1;
            Ok(messages.clone().into_bytes())
        })
        .expect("Fresh report");
    assert_eq!(runs, 1);
    // Facts that the rebuild did not write either are named, after one
    // retry only.
    view.remove(&sidecar);
    view.directory(&fingerprint);
    runs = 0;
    let report = collector
        .repaired(&view, "runtime", || {
            runs += 1;
            if runs == 2 {
                view.directory(&fingerprint);
            }
            Ok(messages.clone().into_bytes())
        })
        .expect("report naming the missing facts");
    assert_eq!(runs, 2);
    assert_eq!(report.crates[0].status, "missing compiler facts");
}

#[test]
fn a_fresh_build_renders_the_report_of_its_first_build() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/cache/firmware");
    let collector = collector(manifest, release, release);
    let records = serde_json::json!([{"bytes":8192,"role":"argument","place":"_1",
        "instance":"external::generic::<[u8; 8192]>","ty":"[u8; 8192]","span":"src/lib.rs:1"}]);
    for hash in ["0123456789abcdef", "1111111111111111"] {
        view.file(
            &out(release, "fixture", hash).join(format!("libfixture-{hash}.rlib")),
            hash.as_bytes(),
            1,
        );
        view.file(
            &out(release, "fixture", hash).join(format!("fixture-{hash}.large-values.json")),
            facts(manifest, hash, None, records.clone())
                .to_string()
                .as_bytes(),
            2,
        );
        taken(
            &view,
            &out(release, "fixture", hash).join(format!("fixture-{hash}")),
            "fixture",
            2,
        );
    }
    view.file(
        &out(release, "external", "2222222222222222").join("libexternal-2222222222222222.rlib"),
        b"dependency",
        1,
    );
    taken(
        &view,
        &out(release, "external", "2222222222222222").join("external-2222222222222222"),
        "external",
        2,
    );
    // Two feature variants of the workspace's package, and a dependency.
    let mut variant: Value = serde_json::from_str(&library(
        "fixture",
        manifest,
        release,
        "lib",
        "1111111111111111",
    ))
    .unwrap();
    variant["features"] = serde_json::json!(["variant"]);
    // The same package built for the host, a build script's dependency:
    // its package, target and features are the target unit's.
    let host = library(
        "fixture",
        manifest,
        Path::new("/root/cache/host"),
        "lib",
        "3333333333333333",
    );
    let first = [
        library("fixture", manifest, release, "lib", "0123456789abcdef"),
        library(EXTERNAL, manifest, release, "lib", "2222222222222222"),
        variant.to_string(),
        host.clone(),
    ];
    // Cargo reports a Fresh build's units in another order, the host's
    // twin before the target's here.
    let fresh = [
        first[3].clone(),
        first[2].clone(),
        first[0].clone(),
        first[1].clone(),
    ];
    let rendered = |messages: &[String]| {
        let (mut report, missing) = collector
            .collect(&view, messages.join("\n").as_bytes(), "runtime")
            .expect("collect");
        assert!(missing.is_empty());
        report.rendered().expect("rendered report")
    };
    let (json, text) = rendered(&first);
    assert_eq!(rendered(&fresh), (json, text.clone()));
    assert!(text.contains("external::generic::<[u8; 8192]>"), "{text}");
}

#[test]
fn the_workspace_is_its_members_and_the_build_directory_cargo_names() {
    let view = View::default();
    let member = Path::new("/repository/tools/member/Cargo.toml");
    let external = Path::new("/repository/external/Cargo.toml");
    view.file(member, b"", 1);
    view.file(external, b"", 1);
    // `cargo metadata --no-deps` lists a path dependency below the root
    // among the packages, but not among the workspace's members.
    let stdout = serde_json::json!({
        "packages": [
            { "id": "path+file:///repository/tools/member#0.1.0", "name": "member",
              "manifest_path": member },
            { "id": "path+file:///repository/external#0.1.0", "name": "external",
              "manifest_path": external },
        ],
        "workspace_members": ["path+file:///repository/tools/member#0.1.0"],
        "build_directory": "/build",
        "target_directory": "/cache",
    })
    .to_string();
    let found = workspace(&view, stdout.as_bytes()).unwrap();
    let names = found
        .packages
        .iter()
        .map(|package| (package.name.as_str(), package.manifest_path.as_path()))
        .collect::<Vec<_>>();
    assert_eq!(names, [("member", member)]);
    assert_eq!(found.build_directory, Path::new("/build"));
    // A member's manifest the view cannot resolve is refused, not kept.
    view.remove(member);
    assert!(workspace(&view, stdout.as_bytes()).is_err());
    assert!(workspace(&view, b"not metadata").is_err());
}

#[test]
fn a_links_unit_without_its_taken_facts_is_invalidated_by_its_package_name() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/cache/firmware");
    // The binary's package lies outside the workspace: no large values.
    let collector = Collector {
        packages: BTreeMap::new(),
        ..collector(manifest, release, release)
    };
    let deps = out(release, "serde_core", "2222222222222222");
    let library = deps.join("libserde_core-2222222222222222.rlib");
    let library_stem = deps.join("serde_core-2222222222222222");
    view.file(&library, b"dependency", 1);
    let binary = out(release, "fixture", "0123456789abcdef").join("fixture");
    view.file(&binary, b"elf", 2);
    view.link(&release.join("fixture"), &binary);
    taken(&view, &binary, "fixture", 2);
    link_list(&view, &binary, &[("serde_core", &library_stem)]);
    let messages = [
        serde_json::json!({"reason":"compiler-artifact",
            "package_id":"registry+https://github.com/rust-lang/crates.io-index#serde_core@1.0.228",
            "manifest_path":"/registry/serde_core/Cargo.toml",
            "target":{"name":"serde_core","kind":["lib"]},"filenames":[library]}),
        serde_json::json!({"reason":"compiler-artifact","package_id":"path+file:///root#fixture@0.1.0",
            "manifest_path":manifest,"target":{"name":"fixture","kind":["bin"]},
            "filenames":[release.join("fixture")],"executable":release.join("fixture")}),
    ]
    .map(|message| message.to_string())
    .join("\n");
    let collect = || {
        collector
            .collect(&view, messages.as_bytes(), "runtime")
            .expect("collect")
    };
    let (report, missing) = collect();
    assert_eq!(
        missing,
        [("serde_core".into(), "2222222222222222".into())].into()
    );
    let link = &report.taken[0];
    assert_eq!(
        (link.stage.as_str(), link.binary.as_str()),
        ("runtime", "fixture")
    );
    let names: Vec<&str> = link.fact.missing().map(|unit| unit.name.as_str()).collect();
    assert_eq!(names, ["serde_core"]);
    // A sidecar written for another build of the crate (another hash) is
    // stale, however recent.
    view.file(
        &deps.join("serde_core-2222222222222222.taken.json"),
        &sidecar("serde_core", "another"),
        9,
    );
    let (_, missing) = collect();
    assert_eq!(missing.len(), 1);
    // Its own: checked, the link whole.
    taken(&view, &library_stem, "serde_core", 0);
    let (report, missing) = collect();
    assert!(missing.is_empty());
    assert_eq!(report.taken[0].fact.missing().count(), 0);
    // A binary without its list is its own unit to rebuild.
    view.remove(&oer_build_image_stack::taken::list_path(&binary));
    let (_, missing) = collect();
    assert_eq!(
        missing,
        [("fixture".into(), "0123456789abcdef".into())].into()
    );
    let fingerprint = unit(release, "fixture", "0123456789abcdef").join("fingerprint");
    view.directory(&fingerprint);
    collector.invalidate(&view, &missing).expect("invalidate");
    assert!(!view.holds_directory(&fingerprint));
}

#[test]
fn a_package_ids_name_is_its_specs_or_its_sources_last_segment() {
    assert_eq!(
        package_name("registry+https://github.com/rust-lang/crates.io-index#serde_core@1.0.228"),
        Some("serde_core")
    );
    assert_eq!(
        package_name("path+file:///repository/tools/member#0.1.0"),
        Some("member")
    );
    assert_eq!(package_name("fixture"), None);
}

#[test]
fn of_equal_copied_units_the_one_this_driver_compiled_is_this_builds() {
    let view = View::default();
    let manifest = Path::new("/root/Cargo.toml");
    view.file(manifest, b"fixture", 0);
    let release = Path::new("/root/outputs/firmware");
    let intermediates = Path::new("/root/intermediates/firmware");
    let collector = collector(manifest, release, intermediates);
    // The unit an earlier driver compiled stays beside this build's, with
    // its own hash and the same bytes: the driver's flag changes the hash
    // alone.
    let earlier = out(intermediates, "fixture", "1111111111111111").join("fixture");
    let current = out(intermediates, "fixture", "0123456789abcdef").join("fixture");
    for path in [&earlier, &current] {
        view.file(path, b"the same unit", 10);
    }
    let mut stale: oer_build_image_taken::Sidecar =
        serde_json::from_slice(&sidecar("fixture", "1111111111111111")).unwrap();
    stale.driver_id = "earlier".into();
    view.file(
        &oer_build_image_taken::sidecar_path(&earlier),
        &serde_json::to_vec(&stale).unwrap(),
        11,
    );
    taken(&view, &current, "fixture", 11);
    let uplift = release.join("fixture");
    view.copy(&uplift, &current, 12);
    let artifact: Artifact = serde_json::from_value(serde_json::json!({
        "reason":"compiler-artifact","package_id":"fixture","manifest_path":manifest,
        "target":{"name":"fixture","kind":["bin"]},"filenames":[uplift],"executable":uplift}))
    .expect("Cargo artifact");
    assert_eq!(
        collector
            .artifact(&view, &artifact)
            .expect("this build's unit"),
        current
    );
    // Two equal units of this driver stay ambiguous: content cannot tell
    // them apart and neither is older.
    taken(&view, &earlier, "fixture", 11);
    assert!(
        collector
            .artifact(&view, &artifact)
            .unwrap_err()
            .to_string()
            .contains("ambiguous copied Cargo artifact")
    );
}

#[test]
fn the_metadata_names_the_build_s_target_directory_over_an_inherited_one() {
    let mut inherited = Program::new("cargo");
    inherited.env("CARGO_TARGET_DIR", "/elsewhere");
    let command = metadata_command(
        inherited,
        Path::new("/root"),
        Path::new("/root/target/fw/cargo"),
    );
    let target: Vec<_> = command
        .get_envs()
        .filter(|(name, _)| *name == "CARGO_TARGET_DIR")
        .collect();
    assert_eq!(
        target,
        [(
            std::ffi::OsStr::new("CARGO_TARGET_DIR"),
            Some(std::ffi::OsStr::new("/root/target/fw/cargo"))
        )]
    );
}
