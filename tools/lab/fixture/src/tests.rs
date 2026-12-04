//! The installation, its inspection and admission on a file system in
//! memory: the host's tree is a [`Memory`], the prepared bundle is read from
//! it by [`InMemory`], and the system's other effects (the locks, `visudo`,
//! the helpers) are the stand-ins below.

use std::{
    io,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{Errno, Fault, FileSystem, Kind, Memory, Metadata, Operation};
use sha2::{Digest as _, Sha256};

use super::*;
use crate::{
    admission::linux::{Committed, admit_at, granted, lease_file},
    model::validate_adapters,
    transaction::linux::{
        Directory, Effects, Held, Layout, LockFile, Member, Opened, Prepared, Stage, apply,
        hostapd_idle, hostapd_pid, hostapd_pid_file, inspect_existing, lock_file, policy_bytes,
        settle_lock, trusted_visudo,
    },
};

const OPERATOR: &str = "fixture_test";
/// The operator's user and group, who prepared the bundle.
const OPERATOR_UID: u32 = 1000;
/// The user and group the layout's files belong to: not [`Memory`]'s
/// default owner, so every chown the installer makes shows.
const INSTALLER: (u32, u32) = (7, 8);
const STATE: &str = "/var/lib/open-radio/fixture/linux-net";
const HOME: &str = "/home/fixture_test";
const SCHEMA_15_NETWORK_CONTRACT: &str = "schema=15 station_ap=ht20,ht40,he20 legacy_ap=dsss client=ht,non-ht client_aqm=1 observer=20,40 managed=1 rfkill=restore";

/// Every operation that changes the tree.
const WRITES: [Operation; 10] = [
    Operation::CreateDir,
    Operation::RemoveDir,
    Operation::RemoveDirAll,
    Operation::CreateSymlink,
    Operation::SetMode,
    Operation::SetOwner,
    Operation::CreateNew,
    Operation::Copy,
    Operation::Rename,
    Operation::RemoveFile,
];

fn state(name: &str) -> PathBuf {
    Path::new(STATE).join(name)
}

/// The host before any installation: the system's directories and its
/// main sudoers file, root's, and the operator's home, the operator's.
fn system() -> Memory {
    let fs = Memory::new();
    fs.put(Path::new("/etc/sudoers"), b"Defaults env_reset\n")
        .unwrap();
    fs.set_mode(Path::new("/etc/sudoers"), 0o440).unwrap();
    for directory in [
        STATE,
        "/etc/sudoers.d",
        "/usr/local/libexec",
        "/usr/local/sbin",
        HOME,
    ] {
        directories(&fs, Path::new(directory));
    }
    installer_owns(&fs, Path::new("/"));
    fs.set_owner(Path::new(HOME), OPERATOR_UID, OPERATOR_UID)
        .unwrap();
    fs
}

/// `path` and every missing directory above it, mode 0755.
fn directories(fs: &Memory, path: &Path) {
    let mut ancestors: Vec<&Path> = path.ancestors().collect();
    ancestors.reverse();
    for directory in ancestors {
        if fs.kind(directory).unwrap().is_none() {
            fs.create_dir(directory).unwrap();
            fs.set_mode(directory, 0o755).unwrap();
        }
    }
}

/// Every node at and below `path`, the operator's home and links aside,
/// given to [`INSTALLER`], as the system's files are.
fn installer_owns(fs: &Memory, path: &Path) {
    let mut pending = vec![path.to_owned()];
    while let Some(path) = pending.pop() {
        if path == Path::new(HOME) {
            continue;
        }
        match fs.symlink_metadata(&path).unwrap().kind {
            Kind::Link => continue,
            Kind::Directory => pending.extend(
                fs.names(&path)
                    .unwrap()
                    .into_iter()
                    .map(|name| path.join(name)),
            ),
            Kind::File | Kind::Other => {}
        }
        fs.set_owner(&path, INSTALLER.0, INSTALLER.1).unwrap();
    }
}

/// Every node at and below `path` but links, each with its owner.
fn owners(fs: &Memory, path: &Path) -> Vec<(PathBuf, (u32, u32))> {
    let mut found = Vec::new();
    let mut pending = vec![path.to_owned()];
    while let Some(path) = pending.pop() {
        let metadata = fs.symlink_metadata(&path).unwrap();
        match metadata.kind {
            Kind::Link => continue,
            Kind::Directory => pending.extend(
                fs.names(&path)
                    .unwrap()
                    .into_iter()
                    .map(|name| path.join(name)),
            ),
            Kind::File | Kind::Other => {}
        }
        found.push((path, (metadata.uid, metadata.gid)));
    }
    found
}

/// The system's layout, owned by [`INSTALLER`].
fn layout() -> Layout {
    Layout::of(Provider::LinuxNet, INSTALLER.0, INSTALLER.1)
}

/// The installation's transaction directories: none is left once an
/// apply has decided.
fn transactions(fs: &Memory) -> Vec<std::ffi::OsString> {
    fs.names(&state("transactions")).unwrap()
}

/// Every path a change of the tree named since `fs` was made.
fn written(fs: &Memory) -> Vec<PathBuf> {
    WRITES
        .into_iter()
        .flat_map(|operation| fs.asked(operation))
        .collect()
}

/// A lock the stand-in holds.
struct TestLock;

impl Held for TestLock {
    fn release(self) -> crate::Result<()> {
        Ok(())
    }
}

struct TestEffects {
    fs: Memory,
    fail: Option<Stage>,
    panic: Option<Stage>,
    reject_candidate: bool,
    /// Refuse the receipt's creation (`EACCES`) from `Stage::Receipt` on.
    refuse_receipt: bool,
    /// The generation whose helper's capabilities are refused.
    refuse_capabilities: Option<String>,
    /// The lock files another holds.
    busy: Vec<PathBuf>,
    /// Each lock asked, with the file it must be.
    locked: Vec<(PathBuf, LockFile)>,
    calls: Vec<&'static str>,
}

impl TestEffects {
    fn passing(fs: &Memory) -> Self {
        Self {
            fs: fs.clone(),
            fail: None,
            panic: None,
            reject_candidate: false,
            refuse_receipt: false,
            refuse_capabilities: None,
            busy: Vec::new(),
            locked: Vec::new(),
            calls: Vec::new(),
        }
    }
}

impl Effects for TestEffects {
    type Lock = TestLock;

    fn lock(&mut self, path: &Path, file: LockFile) -> crate::Result<Option<TestLock>> {
        self.locked.push((path.to_owned(), file));
        Ok((!self.busy.iter().any(|busy| busy == path)).then_some(TestLock))
    }

    fn checkpoint(&mut self, stage: Stage) -> crate::Result<()> {
        if self.panic == Some(stage) {
            panic!("simulated abrupt termination at {stage:?}");
        }
        if self.fail == Some(stage) {
            return Err(format!("injected failure at {stage:?}").into());
        }
        if stage == Stage::Receipt && self.refuse_receipt {
            self.fs
                .fail(Operation::CreateNew, Fault::Refuse(Errno::ACCESS));
        }
        Ok(())
    }

    fn validate_candidate(&mut self, _layout: &Layout, candidate: &Path) -> crate::Result<()> {
        self.calls.push("candidate-policy");
        let policy = String::from_utf8(self.fs.read(candidate)?)?;
        if self.reject_candidate || !policy.contains("NOPASSWD") {
            return Err("candidate policy rejected".into());
        }
        Ok(())
    }

    fn validate_effective(&mut self, _layout: &Layout) -> crate::Result<()> {
        self.calls.push("effective-policy");
        Ok(())
    }

    fn verify_capabilities(&mut self, helper: &Path, expected: &str) -> crate::Result<()> {
        self.calls.push("capabilities");
        if let Some(generation) = &self.refuse_capabilities
            && helper.starts_with(state("generations").join(generation))
        {
            return Err("capabilities mismatch (refused)".into());
        }
        let imported = String::from_utf8(self.fs.read(helper)?)?;
        if !imported.contains(expected) {
            return Err("capabilities mismatch".into());
        }
        Ok(())
    }

    fn require_provider_idle(&mut self, _provider: Provider) -> crate::Result<()> {
        self.calls.push("provider-idle");
        Ok(())
    }
}

/// The prepared bundle at `path` in a [`Memory`], read as the host's walk
/// reads it: a link on the way or at a member is refused (`ELOOP`), as
/// `O_NOFOLLOW` refuses it, before anything follows it.
struct InMemory {
    fs: Memory,
    path: PathBuf,
}

struct InMemoryDirectory {
    fs: Memory,
    path: PathBuf,
}

/// What `path` itself is in `fs`, a link refused as `O_NOFOLLOW` refuses it.
fn unfollowed(fs: &Memory, path: &Path) -> crate::Result<Metadata> {
    let metadata = fs.symlink_metadata(path)?;
    if metadata.kind == Kind::Link {
        return Err(io::Error::from_raw_os_error(Errno::LOOP.raw_os_error()).into());
    }
    Ok(metadata)
}

impl Prepared for InMemory {
    type Directory = InMemoryDirectory;

    fn open(&self) -> crate::Result<InMemoryDirectory> {
        let mut ancestors: Vec<&Path> = self.path.ancestors().collect();
        ancestors.reverse();
        for directory in ancestors {
            if unfollowed(&self.fs, directory)?.kind != Kind::Directory {
                return Err(io::Error::from_raw_os_error(Errno::NOTDIR.raw_os_error()).into());
            }
        }
        Ok(InMemoryDirectory {
            fs: self.fs.clone(),
            path: self.path.clone(),
        })
    }
}

impl Directory for InMemoryDirectory {
    fn metadata(&self) -> crate::Result<Metadata> {
        unfollowed(&self.fs, &self.path)
    }

    fn directory(&self, name: &str) -> crate::Result<Self> {
        let path = self.path.join(name);
        if unfollowed(&self.fs, &path)?.kind != Kind::Directory {
            return Err(io::Error::from_raw_os_error(Errno::NOTDIR.raw_os_error()).into());
        }
        Ok(Self {
            fs: self.fs.clone(),
            path,
        })
    }

    fn file(&self, name: &str) -> crate::Result<Member> {
        let path = self.path.join(name);
        let metadata = unfollowed(&self.fs, &path)?;
        Ok(Member {
            metadata,
            bytes: Box::new(io::Cursor::new(self.fs.read(&path)?)),
        })
    }
}

fn artifact_declarations(provider: Provider, suffix: &str) -> Vec<(Artifact, Vec<u8>)> {
    let network = format!(
        "#!/bin/sh\ntest \"$1\" = capabilities && printf '%s\\n' '{}'\n# {suffix}\n",
        if suffix == "schema-15" {
            SCHEMA_15_NETWORK_CONTRACT
        } else {
            Provider::LinuxNet.runtime_contract()
        }
    );
    let entries: Vec<(ArtifactRole, &str, &str, u32, Vec<u8>)> = match provider {
        Provider::LinuxNet => vec![
            (
                ArtifactRole::NetworkClient,
                "open-radio-net-client",
                "/usr/local/libexec/open-radio-net-client",
                0o555,
                format!("client-{suffix}").into_bytes(),
            ),
            (
                ArtifactRole::Udhcpc,
                "udhcpc",
                "/usr/local/libexec/open-radio-udhcpc",
                0o555,
                format!("udhcpc-{suffix}").into_bytes(),
            ),
            (
                ArtifactRole::UdhcpcProvenance,
                "udhcpc-provenance.json",
                "/usr/local/libexec/open-radio-udhcpc.json",
                0o444,
                format!("{{\"generation\":\"{suffix}\"}}\n").into_bytes(),
            ),
            (
                ArtifactRole::NetworkLauncher,
                "open-radio-net-launcher",
                "/usr/local/libexec/open-radio-net-launcher",
                0o555,
                format!("network-launcher-{suffix}").into_bytes(),
            ),
            (
                ArtifactRole::NetworkHelper,
                "open-radio-net",
                "/usr/local/sbin/open-radio-net",
                0o555,
                network.into_bytes(),
            ),
            (
                ArtifactRole::ProbeLauncher,
                "open-radio-probe-launcher",
                "/usr/local/libexec/open-radio-probe-launcher",
                0o555,
                format!("probe-launcher-{suffix}").into_bytes(),
            ),
            (
                ArtifactRole::ProbeHelper,
                "open-radio-probe",
                "/usr/local/libexec/open-radio-probe",
                0o555,
                format!("probe-{suffix}").into_bytes(),
            ),
            (
                ArtifactRole::Hostapd,
                "open-radio-hostapd",
                "/usr/local/libexec/open-radio-hostapd",
                0o555,
                format!("hostapd-{suffix}").into_bytes(),
            ),
            (
                ArtifactRole::HostapdProvenance,
                "open-radio-hostapd.json",
                "/usr/local/libexec/open-radio-hostapd.json",
                0o444,
                format!("{{\"generation\":\"{suffix}\"}}\n").into_bytes(),
            ),
        ],
    };
    entries
        .into_iter()
        .map(|(role, name, target, mode, bytes)| {
            (
                Artifact {
                    role,
                    file_name: name.to_owned(),
                    target: target.into(),
                    size_bytes: bytes.len() as u64,
                    sha256: format!("{:x}", Sha256::digest(&bytes)),
                    mode,
                },
                bytes,
            )
        })
        .collect()
}

/// Put `path` in `fs` with `bytes`, the operator's, with `mode`.
fn operator_file(fs: &Memory, path: &Path, bytes: &[u8], mode: u32) {
    fs.put(path, bytes).unwrap();
    fs.set_mode(path, mode).unwrap();
    fs.set_owner(path, OPERATOR_UID, OPERATOR_UID).unwrap();
}

/// The operator's prepared bundle of `provider` named by `suffix`, in the
/// operator's home.
fn make_bundle(fs: &Memory, provider: Provider, suffix: &str) -> (InMemory, Bundle) {
    let bundle_directory = Path::new(HOME).join(format!("bundle-{}-{suffix}", provider.as_str()));
    let artifact_directory = bundle_directory.join("artifacts");
    let declarations = artifact_declarations(provider, suffix);
    for (artifact, bytes) in &declarations {
        operator_file(
            fs,
            &artifact_directory.join(&artifact.file_name),
            bytes,
            artifact.mode,
        );
    }
    for directory in [&bundle_directory, &artifact_directory] {
        fs.set_owner(directory, OPERATOR_UID, OPERATOR_UID).unwrap();
    }
    fs.set_mode(&bundle_directory, 0o700).unwrap();
    let mut bundle = Bundle {
        schema: BUNDLE_SCHEMA,
        provider,
        generation: String::new(),
        operator: OPERATOR.to_owned(),
        source: SourceIdentity {
            commit: "1".repeat(40),
            dirty: true,
            workspace_state_sha256: format!("{:x}", Sha256::digest(suffix.as_bytes())),
        },
        runtime_contract: provider.runtime_contract().to_owned(),
        allowed_bluetooth_adapters: Vec::new(),
        artifacts: declarations
            .into_iter()
            .map(|(artifact, _)| artifact)
            .collect(),
    };
    bundle.generation = bundle_hash(&bundle);
    operator_file(
        fs,
        &bundle_directory.join("bundle.json"),
        &serde_json::to_vec_pretty(&bundle).unwrap(),
        0o644,
    );
    (
        InMemory {
            fs: fs.clone(),
            path: bundle_directory,
        },
        bundle,
    )
}

fn bundle_hash(bundle: &Bundle) -> String {
    let mut identity = bundle.clone();
    identity.generation.clear();
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity).unwrap())
    )
}

fn try_apply(
    fs: &Memory,
    bundle: &InMemory,
    operator: &str,
    effects: &mut TestEffects,
) -> crate::Result<InstallResult> {
    apply(
        fs,
        &layout(),
        Provider::LinuxNet,
        bundle,
        operator,
        OPERATOR_UID,
        effects,
    )
}

fn test_apply(fs: &Memory, bundle: &InMemory, effects: &mut TestEffects) -> InstallResult {
    try_apply(fs, bundle, OPERATOR, effects).unwrap()
}

fn passing_apply(fs: &Memory, bundle: &InMemory) -> InstallResult {
    test_apply(fs, bundle, &mut TestEffects::passing(fs))
}

/// The committed generation admission finds in `fs`, [`INSTALLER`]'s.
fn admit(fs: &Memory) -> crate::Result<Committed> {
    admit_at(fs, Provider::LinuxNet, INSTALLER.0, INSTALLER.1, |_| Ok(()))
        .map(|(_, committed)| committed)
}

/// Whether no entry is at `path` itself, a link that names nothing being
/// one.
fn absent(fs: &Memory, path: &Path) -> bool {
    fs.symlink_metadata(path)
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn current(fs: &Memory) -> PathBuf {
    fs.read_link(&state("current")).unwrap()
}

fn target(role: ArtifactRole) -> &'static str {
    Provider::LinuxNet
        .artifact_specs()
        .iter()
        .find(|spec| spec.role == role)
        .unwrap()
        .target
}

// Model a committed schema-15 install directly: the new installer must not be
// used to admit or construct the old, smaller artifact contract.
fn six_artifact_installation() -> (Memory, Bundle) {
    let fs = system();
    let (_, mut old) = make_bundle(&fs, Provider::LinuxNet, "schema-15");
    old.runtime_contract = SCHEMA_15_NETWORK_CONTRACT.into();
    old.artifacts.retain(|artifact| {
        !matches!(
            artifact.role,
            ArtifactRole::NetworkClient | ArtifactRole::Udhcpc | ArtifactRole::UdhcpcProvenance
        )
    });
    old.generation = bundle_hash(&old);
    assert_eq!(old.artifacts.len(), 6);
    let generation = state("generations").join(&old.generation);
    for (artifact, bytes) in artifact_declarations(Provider::LinuxNet, "schema-15") {
        if !old
            .artifacts
            .iter()
            .any(|installed| installed.role == artifact.role)
        {
            continue;
        }
        let payload = generation.join(&artifact.file_name);
        fs.put(&payload, &bytes).unwrap();
        fs.set_mode(&payload, artifact.mode).unwrap();
        if artifact.role.is_launcher() {
            fs.copy(&payload, &artifact.target).unwrap();
        } else {
            fs.create_symlink(
                &state("current").join(&artifact.file_name),
                &artifact.target,
            )
            .unwrap();
        }
    }
    fs.set_mode(&generation, 0o555).unwrap();
    fs.create_symlink(
        &Path::new("generations").join(&old.generation),
        &state("current"),
    )
    .unwrap();
    let policy = Path::new("/etc/sudoers.d/open-radio-net");
    for path in [policy, &generation.join("sudoers.policy")] {
        fs.put(path, b"# installed schema-15 policy\n").unwrap();
        fs.set_mode(path, 0o440).unwrap();
    }
    let receipt = InstallResult {
        schema: RECEIPT_SCHEMA,
        provider: old.provider,
        transaction: "previous-install".into(),
        generation: old.generation.clone(),
        source: old.source.clone(),
        artifacts: old.artifacts.clone(),
        runtime_contract: old.runtime_contract.clone(),
        policy_sha256: oer_tools_os_durable::sha256_bytes(&fs.read(policy).unwrap()),
        previous_generation: None,
        checks: vec![],
        state: InstallState::SoftwareVerified,
        changed: true,
        activation_committed: true,
        software_verified: true,
        hardware_acceptance_performed: false,
        primary_error: None,
        recovery_error: None,
    };
    fs.put(
        &state("receipt.json"),
        &serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
    fs.set_mode(&state("receipt.json"), 0o444).unwrap();
    installer_owns(&fs, Path::new("/"));
    (fs, old)
}

#[test]
fn six_artifact_generation_is_classified_readonly_and_upgrades_to_nine() {
    let (fs, old) = six_artifact_installation();
    let receipt_before = fs.read(&state("receipt.json")).unwrap();
    let before = written(&fs);
    assert_eq!(
        inspect_existing(&fs, &layout(), Provider::LinuxNet).unwrap(),
        ExistingInstallation::Versioned(old.generation.clone())
    );
    // The inspection changes nothing.
    assert_eq!(written(&fs), before);
    assert_eq!(fs.read(&state("receipt.json")).unwrap(), receipt_before);
    for absent in ["session.lock", "transactions", "receipts"] {
        assert_eq!(fs.kind(&state(absent)).unwrap(), None, "{absent}");
    }
    for spec in Provider::LinuxNet.artifact_specs() {
        if !old
            .artifacts
            .iter()
            .any(|artifact| artifact.role == spec.role)
        {
            assert!(fs.symlink_metadata(Path::new(spec.target)).is_err());
        }
    }
    let (bundle, new) = make_bundle(&fs, Provider::LinuxNet, "nine");
    let result = passing_apply(&fs, &bundle);
    assert_eq!(
        result.state,
        InstallState::SoftwareVerified,
        "{:?}",
        result.primary_error
    );
    assert_eq!(
        result.previous_generation.as_deref(),
        Some(old.generation.as_str())
    );
    assert_eq!(result.artifacts.len(), 9);
    assert_eq!(
        inspect_existing(&fs, &layout(), Provider::LinuxNet).unwrap(),
        ExistingInstallation::Versioned(new.generation)
    );
    for spec in Provider::LinuxNet.artifact_specs() {
        assert_eq!(
            fs.kind(Path::new(spec.target)).unwrap(),
            Some(Kind::File),
            "{}",
            spec.target
        );
    }
}

#[test]
fn failed_six_to_nine_upgrade_restores_six_and_removes_added_paths() {
    for stage in [
        Stage::Imported,
        Stage::LinksPrepared,
        Stage::PolicyPublished,
        Stage::Activated,
        Stage::SoftwareVerified,
    ] {
        let (fs, old) = six_artifact_installation();
        let receipt_before = fs.read(&state("receipt.json")).unwrap();
        let policy = Path::new("/etc/sudoers.d/open-radio-net");
        let policy_before = fs.read(policy).unwrap();
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "nine");
        let mut effects = TestEffects::passing(&fs);
        effects.fail = Some(stage);
        let result = test_apply(&fs, &bundle, &mut effects);
        assert_eq!(
            result.state,
            InstallState::RolledBack,
            "{stage:?}: {:?}",
            result.primary_error
        );
        assert_eq!(fs.read(&state("receipt.json")).unwrap(), receipt_before);
        assert_eq!(fs.read(policy).unwrap(), policy_before);
        assert_eq!(
            inspect_existing(&fs, &layout(), Provider::LinuxNet).unwrap(),
            ExistingInstallation::Versioned(old.generation)
        );
        for role in [
            ArtifactRole::NetworkClient,
            ArtifactRole::Udhcpc,
            ArtifactRole::UdhcpcProvenance,
        ] {
            assert!(
                fs.symlink_metadata(Path::new(target(role))).is_err(),
                "{stage:?} {role:?}"
            );
        }
    }
}

#[test]
fn preview_defers_sudoers_but_apply_still_requires_an_intact_policy() {
    for mode in [None, Some(0o644), Some(0o777)] {
        let (fs, old) = six_artifact_installation();
        let policy = Path::new("/etc/sudoers.d/open-radio-net");
        match mode {
            None => fs.remove_file(policy).unwrap(),
            Some(mode) => fs.set_mode(policy, mode).unwrap(),
        }
        assert_eq!(
            inspect_existing(&fs, &layout(), Provider::LinuxNet).unwrap(),
            ExistingInstallation::Versioned(old.generation.clone())
        );
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "nine");
        assert!(try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs)).is_err());
        assert_eq!(current(&fs), Path::new("generations").join(&old.generation));
    }
}

#[test]
fn missing_artifact_from_installed_six_is_rejected_by_preview_and_apply() {
    for generation_file in [false, true] {
        for role in [
            ArtifactRole::NetworkLauncher,
            ArtifactRole::NetworkHelper,
            ArtifactRole::HostapdProvenance,
        ] {
            let (fs, old) = six_artifact_installation();
            let artifact = old
                .artifacts
                .iter()
                .find(|artifact| artifact.role == role)
                .unwrap();
            let missing = if generation_file {
                state("generations")
                    .join(&old.generation)
                    .join(&artifact.file_name)
            } else {
                artifact.target.clone()
            };
            fs.remove_file(&missing).unwrap();
            let preview_error = inspect_existing(&fs, &layout(), Provider::LinuxNet)
                .unwrap_err()
                .to_string();
            let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "nine");
            let apply_error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
                .unwrap_err()
                .to_string();
            assert_eq!(apply_error, preview_error);
            assert!(fs.symlink_metadata(&missing).is_err());
        }
    }
}

#[test]
fn unowned_new_paths_and_unexpected_existing_symlinks_are_never_overwritten() {
    for (role, symlink) in [
        (ArtifactRole::NetworkClient, false),
        (ArtifactRole::NetworkClient, true),
        (ArtifactRole::NetworkHelper, true),
    ] {
        let (fs, _) = six_artifact_installation();
        let spec = Provider::LinuxNet
            .artifact_specs()
            .iter()
            .find(|spec| spec.role == role)
            .unwrap();
        let path = Path::new(spec.target);
        if role == ArtifactRole::NetworkHelper {
            fs.remove_file(path).unwrap();
        }
        let named = if role == ArtifactRole::NetworkClient {
            spec.name
        } else {
            "wrong-artifact"
        };
        if symlink {
            // Even a controlled-looking symlink is foreign for a new role.
            fs.create_symlink(&state("current").join(named), path)
                .unwrap();
        } else {
            fs.put(path, b"unmanaged").unwrap();
        }
        let preview_error = inspect_existing(&fs, &layout(), Provider::LinuxNet)
            .unwrap_err()
            .to_string();
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "nine");
        let apply_error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
            .unwrap_err()
            .to_string();
        assert_eq!(apply_error, preview_error);
        if symlink {
            assert!(fs.read_link(path).unwrap().ends_with(named));
        } else {
            assert_eq!(fs.read(path).unwrap(), b"unmanaged");
        }
    }
}

#[test]
fn plans_are_provider_specific_deterministic_and_offline() {
    let fs = Memory::new();
    let root = Path::new("/checkout");
    let net = build_plan(&fs, root, Provider::LinuxNet).unwrap();
    assert_eq!(net, build_plan(&fs, root, Provider::LinuxNet).unwrap());
    assert_eq!(net.provider, Provider::LinuxNet);
    assert!(net.build_steps.iter().any(|step| step.contains("hostapd")));
    assert!(
        net.artifacts
            .iter()
            .all(|item| item.state == ArtifactState::Missing)
    );
    assert!(!net.automatic_hardware_checks);
    assert!(net.allowed_bluetooth_adapters.is_empty());

    // A prepared source is present; a directory in its place is not.
    let [first, second, ..] = Provider::LinuxNet.artifact_specs() else {
        unreachable!("the provider installs more than two artifacts")
    };
    fs.put(&root.join(first.source), b"built").unwrap();
    fs.put(&root.join(second.source).join("inner"), b"")
        .unwrap();
    let states: Vec<ArtifactState> = build_plan(&fs, root, Provider::LinuxNet)
        .unwrap()
        .artifacts
        .into_iter()
        .take(2)
        .map(|item| item.state)
        .collect();
    assert_eq!(
        states,
        [ArtifactState::PresentUnverified, ArtifactState::Missing]
    );
}

#[test]
fn no_bundle_admits_a_bluetooth_adapter() {
    assert_eq!(validate_adapters(&[]).unwrap(), Vec::<String>::new());
    for adapter in ["hci0", "hci2"] {
        assert!(validate_adapters(&[adapter.into()]).is_err(), "{adapter}");
    }
    let fs = system();
    let (bundle_path, mut bundle) = make_bundle(&fs, Provider::LinuxNet, "adapter");
    bundle.allowed_bluetooth_adapters = vec!["hci0".into()];
    bundle.generation = bundle_hash(&bundle);
    fs.put(
        &bundle_path.path.join("bundle.json"),
        &serde_json::to_vec_pretty(&bundle).unwrap(),
    )
    .unwrap();
    let error = try_apply(&fs, &bundle_path, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("Bluetooth adapter"), "{error}");
}

#[test]
fn fresh_repeat_and_upgrade_use_complete_generations() {
    let fs = system();
    let (first_path, first) = make_bundle(&fs, Provider::LinuxNet, "first");
    let result = passing_apply(&fs, &first_path);
    assert_eq!(
        result.state,
        InstallState::SoftwareVerified,
        "{:?}",
        result.primary_error
    );
    assert!(result.changed);
    assert!(transactions(&fs).is_empty());
    let stable = Path::new("/usr/local/sbin/open-radio-net");
    assert_eq!(
        fs.read(stable).unwrap(),
        artifact_declarations(Provider::LinuxNet, "first")[4].1
    );
    // What the installer made it gave to the layout's owner.
    for root in [STATE, "/usr/local", "/etc/sudoers.d"] {
        for (path, owner) in owners(&fs, Path::new(root)) {
            assert_eq!(owner, INSTALLER, "{}", path.display());
        }
    }

    let repeat = passing_apply(&fs, &first_path);
    assert_eq!(repeat.state, InstallState::SoftwareVerified);
    assert!(!repeat.changed);

    let (second_path, second) = make_bundle(&fs, Provider::LinuxNet, "second");
    let upgrade = passing_apply(&fs, &second_path);
    assert_eq!(
        upgrade.previous_generation.as_deref(),
        Some(first.generation.as_str())
    );
    assert_eq!(upgrade.generation, second.generation);
    assert_eq!(
        fs.read(stable).unwrap(),
        artifact_declarations(Provider::LinuxNet, "second")[4].1
    );
    assert_eq!(
        fs.kind(&state("generations").join(first.generation))
            .unwrap(),
        Some(Kind::Directory)
    );
    // The leases are the lock's: no installation replaces their files.
    let written = written(&fs);
    for lease in [
        state("session.lock"),
        PathBuf::from("/var/lib/open-radio/fixture/install.lock"),
    ] {
        assert!(!written.contains(&lease), "{}", lease.display());
    }
}

#[test]
fn an_installation_holds_the_installation_lock_then_the_session_lock() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "locks");
    let mut effects = TestEffects::passing(&fs);
    test_apply(&fs, &bundle, &mut effects);
    assert_eq!(
        effects.locked,
        [
            (
                PathBuf::from("/var/lib/open-radio/fixture/install.lock"),
                LockFile {
                    mode: 0o600,
                    uid: INSTALLER.0,
                    gid: INSTALLER.1
                }
            ),
            (
                state("session.lock"),
                LockFile {
                    mode: 0o644,
                    uid: INSTALLER.0,
                    gid: INSTALLER.1
                }
            ),
        ]
    );
}

#[test]
fn post_install_dispatch_contains_only_policy_bytes_and_capabilities_checks() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "software-only");
    let mut effects = TestEffects::passing(&fs);
    let result = test_apply(&fs, &bundle, &mut effects);
    assert_eq!(result.state, InstallState::SoftwareVerified);
    assert_eq!(
        effects.calls,
        [
            "provider-idle",
            "candidate-policy",
            "effective-policy",
            "effective-policy",
            "capabilities"
        ]
    );
}

#[test]
fn invalid_candidate_rolls_back_without_replacing_old_bytes_or_policy() {
    let fs = system();
    let (first, _) = make_bundle(&fs, Provider::LinuxNet, "old");
    let installed = passing_apply(&fs, &first);
    let stable = Path::new("/usr/local/sbin/open-radio-net");
    let policy = Path::new("/etc/sudoers.d/open-radio-net");
    let old_bytes = fs.read(stable).unwrap();
    let old_policy = fs.read(policy).unwrap();
    let (second, _) = make_bundle(&fs, Provider::LinuxNet, "new");
    let mut effects = TestEffects::passing(&fs);
    effects.reject_candidate = true;
    let rejected = test_apply(&fs, &second, &mut effects);
    assert_eq!(rejected.state, InstallState::RolledBack);
    assert!(rejected.primary_error.unwrap().contains("candidate policy"));
    assert!(transactions(&fs).is_empty());
    assert_eq!(fs.read(stable).unwrap(), old_bytes);
    assert_eq!(fs.read(policy).unwrap(), old_policy);
    assert_eq!(
        current(&fs),
        PathBuf::from("generations").join(installed.generation)
    );
}

#[test]
fn effective_policy_failure_rolls_back_and_never_runs_capabilities() {
    struct EffectiveReject {
        effective_calls: usize,
    }
    impl Effects for EffectiveReject {
        type Lock = TestLock;
        fn lock(&mut self, _: &Path, _: LockFile) -> crate::Result<Option<TestLock>> {
            Ok(Some(TestLock))
        }
        fn validate_candidate(&mut self, _: &Layout, _: &Path) -> crate::Result<()> {
            Ok(())
        }
        fn validate_effective(&mut self, _: &Layout) -> crate::Result<()> {
            self.effective_calls += 1;
            if self.effective_calls == 1 {
                Err("effective policy conflict".into())
            } else {
                Ok(())
            }
        }
        fn verify_capabilities(&mut self, _: &Path, _: &str) -> crate::Result<()> {
            panic!("capabilities must not run after policy rejection")
        }
    }

    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "policy-conflict");
    let mut effects = EffectiveReject { effective_calls: 0 };
    let result = apply(
        &fs,
        &layout(),
        Provider::LinuxNet,
        &bundle,
        OPERATOR,
        OPERATOR_UID,
        &mut effects,
    )
    .unwrap();
    assert_eq!(result.state, InstallState::RolledBack);
    assert!(result.primary_error.unwrap().contains("effective policy"));
    assert_eq!(effects.effective_calls, 2);
    assert_eq!(
        fs.kind(Path::new("/etc/sudoers.d/open-radio-net")).unwrap(),
        None
    );
}

#[test]
fn every_control_stage_fails_closed_and_rollback_failure_is_reported() {
    for stage in [
        Stage::Imported,
        Stage::LinksPrepared,
        Stage::CandidateValidated,
        Stage::PolicyPublished,
        Stage::Activated,
        Stage::SoftwareVerified,
    ] {
        let fs = system();
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "failure");
        let mut effects = TestEffects::passing(&fs);
        effects.fail = Some(stage);
        let result = test_apply(&fs, &bundle, &mut effects);
        assert_eq!(result.state, InstallState::RolledBack, "stage {stage:?}");
        assert_eq!(
            fs.kind(Path::new("/usr/local/sbin/open-radio-net"))
                .unwrap(),
            None,
            "stage {stage:?} left a stable helper"
        );
    }

    struct RollbackFailure;
    impl Effects for RollbackFailure {
        type Lock = TestLock;
        fn lock(&mut self, _: &Path, _: LockFile) -> crate::Result<Option<TestLock>> {
            Ok(Some(TestLock))
        }
        fn checkpoint(&mut self, stage: Stage) -> crate::Result<()> {
            if stage == Stage::CandidateValidated || stage == Stage::Rollback {
                return Err(format!("failure at {stage:?}").into());
            }
            Ok(())
        }
        fn validate_candidate(&mut self, _: &Layout, _: &Path) -> crate::Result<()> {
            Ok(())
        }
        fn validate_effective(&mut self, _: &Layout) -> crate::Result<()> {
            Ok(())
        }
        fn verify_capabilities(&mut self, _: &Path, _: &str) -> crate::Result<()> {
            Ok(())
        }
    }
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "rollback");
    let result = apply(
        &fs,
        &layout(),
        Provider::LinuxNet,
        &bundle,
        OPERATOR,
        OPERATOR_UID,
        &mut RollbackFailure,
    )
    .unwrap();
    assert_eq!(result.state, InstallState::RecoveryRequired);
    assert!(result.primary_error.is_some());
    assert!(result.recovery_error.is_some());
    assert!(admit(&fs).is_err());
}

/// Apply `bundle` in `fs` with effects that end the process at `stage`, as
/// a kill does: nothing of the run's own error handling runs.
fn cut_at(fs: &Memory, bundle: &InMemory, stage: Stage) {
    let mut cut = TestEffects::passing(fs);
    cut.panic = Some(stage);
    let cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = try_apply(fs, bundle, OPERATOR, &mut cut);
    }));
    assert!(cut.is_err());
}

/// The refusal's remedy for each path a run cut before its commit left.
fn remedies(refusal: &str) -> Vec<&str> {
    refusal
        .split_once("as a run cut short leaves them: ")
        .and_then(|(_, rest)| rest.split_once("; then run "))
        .map(|(paths, _)| paths.split("; ").collect())
        .unwrap_or_default()
}

#[test]
fn a_run_cut_before_its_commit_is_refused_naming_each_path_it_left() {
    // A fresh installation cut after its stable entries, and one cut after
    // its policy too: none of them is proven the installer's, so none is
    // replaced, and one refusal names every one, the policy included.
    for (stage, policy) in [
        (Stage::LinksPrepared, false),
        (Stage::PolicyPublished, true),
    ] {
        let fs = system();
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "cut");
        cut_at(&fs, &bundle, stage);
        let admitted = admit(&fs).err().unwrap().to_string();
        assert!(
            admitted.ends_with("run `cargo stand fixture install --provider linux-net`"),
            "{admitted}"
        );
        let refused = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
            .unwrap_err()
            .to_string();
        let mut expected: Vec<String> = Provider::LinuxNet
            .artifact_specs()
            .iter()
            .map(|spec| format!("unmanaged fixture file {}: remove it", spec.target))
            .collect();
        if policy {
            expected.push(
                "unmanaged fixture policy /etc/sudoers.d/open-radio-net: remove it".to_owned(),
            );
        }
        assert_eq!(remedies(&refused), expected, "{stage:?}");
        assert!(
            refused.ends_with("then run `cargo stand fixture install --provider linux-net` again"),
            "{refused}"
        );
        // Removed as it says, the next apply installs it.
        for spec in Provider::LinuxNet.artifact_specs() {
            fs.remove_file(Path::new(spec.target)).unwrap();
        }
        if policy {
            fs.remove_file(Path::new("/etc/sudoers.d/open-radio-net"))
                .unwrap();
        }
        assert_eq!(
            passing_apply(&fs, &bundle).state,
            InstallState::SoftwareVerified,
            "{stage:?}"
        );
        assert!(admit(&fs).is_ok(), "{stage:?}");
    }

    // An upgrade cut after its stable entries, and one after its policy:
    // the installed generation is still selected, and neither admission
    // nor the next apply takes what the cut run left for it. Each launcher
    // it replaced names the installed generation's copy, each new path is
    // removed, and the policy names the installed generation's.
    for (stage, policy) in [
        (Stage::LinksPrepared, false),
        (Stage::PolicyPublished, true),
    ] {
        let (fs, old) = six_artifact_installation();
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "nine");
        cut_at(&fs, &bundle, stage);
        let mut expected = Vec::new();
        for spec in Provider::LinuxNet.artifact_specs() {
            let installed = old
                .artifacts
                .iter()
                .find(|artifact| artifact.role == spec.role);
            match installed {
                None => expected.push(format!("unmanaged fixture file {}: remove it", spec.target)),
                Some(artifact) if artifact.role.is_launcher() => expected.push(format!(
                    "installed launcher identity mismatch at {}: copy {STATE}/generations/{}/{} \
                     over it",
                    spec.target, old.generation, artifact.file_name
                )),
                Some(_) => {}
            }
        }
        if policy {
            expected.push(format!(
                "installed fixture policy /etc/sudoers.d/open-radio-net is not the installed \
                 generation's: copy {STATE}/generations/{}/sudoers.policy over it",
                old.generation
            ));
        }
        let admitted = admit(&fs).err().unwrap().to_string();
        assert!(admitted.starts_with("recovery-required: "), "{admitted}");
        assert_eq!(remedies(&admitted), expected, "{stage:?}: {admitted}");
        let refused = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
            .unwrap_err()
            .to_string();
        assert_eq!(remedies(&refused), expected, "{stage:?}: {refused}");
    }
}

#[test]
fn a_run_cut_past_its_commit_is_finished_by_any_apply_which_writes_its_receipt_again() {
    // A fresh installation and an upgrade, each cut after its commit, then
    // the same bundle or another applied.
    for upgrade in [false, true] {
        for stage in [Stage::Activated, Stage::Receipt] {
            for same in [true, false] {
                let fs = if upgrade {
                    six_artifact_installation().0
                } else {
                    system()
                };
                let (bundle, cut) = make_bundle(&fs, Provider::LinuxNet, "cut");
                cut_at(&fs, &bundle, stage);
                let case = format!("upgrade {upgrade}, {stage:?}, same {same}");
                assert_eq!(
                    current(&fs),
                    PathBuf::from("generations").join(&cut.generation),
                    "{case}"
                );
                let admitted = admit(&fs).err().unwrap().to_string();
                assert!(
                    admitted.ends_with(
                        "apply a bundle with `cargo stand fixture install --provider linux-net`, \
                         which writes the installed generation's receipt again first"
                    ),
                    "{case}: {admitted}"
                );
                // The dry run says what the apply will do.
                let previewed = inspect_existing(&fs, &layout(), Provider::LinuxNet)
                    .unwrap_err()
                    .to_string();
                assert!(
                    previewed.contains(
                        "run `cargo stand fixture install --provider linux-net`, whose apply \
                         writes its receipt again first"
                    ),
                    "{case}: {previewed}"
                );
                let (next, expected) = if same {
                    (bundle, cut.clone())
                } else {
                    make_bundle(&fs, Provider::LinuxNet, "next")
                };
                let finished = passing_apply(&fs, &next);
                assert_eq!(finished.state, InstallState::SoftwareVerified, "{case}");
                assert_eq!(finished.generation, expected.generation, "{case}");
                // The receipt written again names the cut run's generation as
                // the one before the next.
                assert_eq!(
                    finished.previous_generation.as_deref(),
                    Some(cut.generation.as_str()),
                    "{case}"
                );
                if !same {
                    let again: InstallResult = serde_json::from_slice(
                        &fs.read(&state("receipts").join(format!("{}.json", cut.generation)))
                            .unwrap(),
                    )
                    .unwrap();
                    assert_eq!(again.state, InstallState::SoftwareVerified, "{case}");
                }
                assert_eq!(
                    current(&fs),
                    PathBuf::from("generations").join(&expected.generation),
                    "{case}"
                );
                // Nothing the cut run left stays.
                assert!(transactions(&fs).is_empty(), "{case}");
                assert!(admit(&fs).is_ok(), "{case}");
            }
        }
    }
}

#[test]
fn a_generation_cut_past_its_commit_that_does_not_verify_is_backed_out_for_the_next() {
    for upgrade in [false, true] {
        let (fs, earlier) = if upgrade {
            let (fs, old) = six_artifact_installation();
            (fs, Some(old.generation))
        } else {
            (system(), None)
        };
        let (broken_bundle, broken) = make_bundle(&fs, Provider::LinuxNet, "broken");
        cut_at(&fs, &broken_bundle, Stage::Activated);
        // Its helper's capabilities are refused from now on.
        let (fixed_bundle, fixed) = make_bundle(&fs, Provider::LinuxNet, "fixed");
        let mut effects = TestEffects::passing(&fs);
        effects.refuse_capabilities = Some(broken.generation.clone());
        let installed = test_apply(&fs, &fixed_bundle, &mut effects);
        assert_eq!(
            installed.state,
            InstallState::SoftwareVerified,
            "upgrade {upgrade}: {:?}",
            installed.primary_error
        );
        assert_eq!(installed.generation, fixed.generation);
        assert_eq!(installed.previous_generation, earlier, "upgrade {upgrade}");
        assert_eq!(
            current(&fs),
            PathBuf::from("generations").join(&fixed.generation)
        );
        assert_eq!(
            fs.kind(&state("generations").join(&broken.generation))
                .unwrap(),
            None
        );
        assert!(transactions(&fs).is_empty());
        assert!(admit(&fs).is_ok(), "upgrade {upgrade}");
    }
}

/// An upgrade from six, or a fresh installation, with the bundle "broken"
/// cut at `Activated`, and effects that refuse its helper's capabilities
/// from now on; the earlier generation, if any.
fn cut_broken(upgrade: bool) -> (Memory, Option<Bundle>, InMemory, TestEffects) {
    let (fs, earlier) = if upgrade {
        let (fs, old) = six_artifact_installation();
        (fs, Some(old))
    } else {
        (system(), None)
    };
    let (broken_bundle, broken) = make_bundle(&fs, Provider::LinuxNet, "broken");
    cut_at(&fs, &broken_bundle, Stage::Activated);
    let mut effects = TestEffects::passing(&fs);
    effects.refuse_capabilities = Some(broken.generation);
    (fs, earlier, broken_bundle, effects)
}

#[test]
fn the_broken_bundle_applied_again_after_its_cut_rolls_back_as_without_the_cut() {
    for upgrade in [false, true] {
        let (fs, earlier, broken_bundle, mut effects) = cut_broken(upgrade);
        let again = test_apply(&fs, &broken_bundle, &mut effects);
        assert_eq!(again.state, InstallState::RolledBack, "upgrade {upgrade}");
        match &earlier {
            // The earlier generation, its entries and its policy are
            // installed again, and admitted.
            Some(earlier) => {
                assert_eq!(
                    current(&fs),
                    PathBuf::from("generations").join(&earlier.generation)
                );
                assert!(admit(&fs).is_ok());
            }
            // Nothing of the broken installation is left.
            None => {
                assert_eq!(fs.kind(&state("current")).unwrap(), None);
                for spec in Provider::LinuxNet.artifact_specs() {
                    assert!(absent(&fs, Path::new(spec.target)), "{}", spec.target);
                }
                assert!(absent(&fs, Path::new("/etc/sudoers.d/open-radio-net")));
            }
        }
        // The good bundle installs with no person.
        let (fixed_bundle, fixed) = make_bundle(&fs, Provider::LinuxNet, "fixed");
        let installed = test_apply(&fs, &fixed_bundle, &mut effects);
        assert_eq!(
            installed.state,
            InstallState::SoftwareVerified,
            "upgrade {upgrade}"
        );
        assert_eq!(installed.generation, fixed.generation);
        assert!(admit(&fs).is_ok(), "upgrade {upgrade}");
    }
}

#[test]
fn a_foreign_link_that_names_nothing_stops_a_back_out_and_is_left() {
    for upgrade in [false, true] {
        let (fs, earlier, _, mut effects) = cut_broken(upgrade);
        let launcher = Path::new(target(ArtifactRole::NetworkLauncher));
        fs.remove_file(launcher).unwrap();
        fs.create_symlink(Path::new("/opt/someone/else"), launcher)
            .unwrap();
        let (fixed_bundle, _) = make_bundle(&fs, Provider::LinuxNet, "fixed");
        let refused = try_apply(&fs, &fixed_bundle, OPERATOR, &mut effects)
            .unwrap_err()
            .to_string();
        let remedy = if upgrade {
            format!(
                "installed launcher {} is not a regular file: remove it and copy \
                 {STATE}/generations/{}/open-radio-net-launcher to its place",
                launcher.display(),
                earlier
                    .as_ref()
                    .map(|earlier| earlier.generation.as_str())
                    .unwrap_or_default()
            )
        } else {
            format!("unmanaged fixture file {}: remove it", launcher.display())
        };
        assert!(
            remedies(&refused).contains(&remedy.as_str()),
            "upgrade {upgrade}: {refused}"
        );
        assert_eq!(
            fs.read_link(launcher).unwrap(),
            Path::new("/opt/someone/else"),
            "upgrade {upgrade}"
        );
    }
}

#[test]
fn a_back_out_cut_short_is_done_again_by_the_next_apply() {
    // A back-out that had put one launcher back when it was cut.
    let (fs, earlier, _, mut effects) = cut_broken(true);
    let earlier = earlier.unwrap();
    let launcher = earlier
        .artifacts
        .iter()
        .find(|artifact| artifact.role.is_launcher())
        .unwrap();
    fs.copy(
        &state("generations")
            .join(&earlier.generation)
            .join(&launcher.file_name),
        &launcher.target,
    )
    .unwrap();
    installer_owns(&fs, &launcher.target);
    let (fixed_bundle, _) = make_bundle(&fs, Provider::LinuxNet, "fixed");
    let installed = test_apply(&fs, &fixed_bundle, &mut effects);
    assert_eq!(installed.state, InstallState::SoftwareVerified);
    assert_eq!(installed.previous_generation, Some(earlier.generation));
    assert!(admit(&fs).is_ok());
}

#[test]
fn an_earlier_generation_that_is_gone_is_refused_with_its_remedy() {
    let (fs, earlier, _, mut effects) = cut_broken(true);
    let earlier = earlier.unwrap();
    let directory = state("generations").join(&earlier.generation);
    fs.remove_dir_all(&directory).unwrap();
    let (fixed_bundle, _) = make_bundle(&fs, Provider::LinuxNet, "fixed");
    let refused = try_apply(&fs, &fixed_bundle, OPERATOR, &mut effects)
        .unwrap_err()
        .to_string();
    assert!(
        refused.starts_with(&format!(
            "the receipt {STATE}/receipt.json names generation {}, whose directory {} is \
             missing or does not verify (",
            earlier.generation,
            directory.display()
        )) && refused
            .ends_with("remove the receipt, and the next apply installs as a fresh installation"),
        "{refused}"
    );
    // Done as it says, the next apply installs.
    fs.remove_file(&state("receipt.json")).unwrap();
    let installed = test_apply(&fs, &fixed_bundle, &mut effects);
    assert_eq!(installed.state, InstallState::SoftwareVerified);
    assert_eq!(installed.previous_generation, None);
    assert!(admit(&fs).is_ok());
}

#[test]
fn the_installed_bundle_applied_again_names_what_a_cut_run_left() {
    let fs = system();
    let (first_bundle, first) = make_bundle(&fs, Provider::LinuxNet, "first");
    passing_apply(&fs, &first_bundle);
    let (second_bundle, _) = make_bundle(&fs, Provider::LinuxNet, "second");
    cut_at(&fs, &second_bundle, Stage::LinksPrepared);
    let refused = try_apply(&fs, &first_bundle, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    let launchers: Vec<String> = first
        .artifacts
        .iter()
        .filter(|artifact| artifact.role.is_launcher())
        .map(|artifact| {
            format!(
                "installed launcher identity mismatch at {}: copy {STATE}/generations/{}/{} over it",
                artifact.target.display(),
                first.generation,
                artifact.file_name
            )
        })
        .collect();
    assert_eq!(remedies(&refused), launchers, "{refused}");
}

#[test]
fn an_apply_removes_the_temporaries_a_cut_run_left_and_only_those() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "temporaries");
    let left = [
        "/usr/local/libexec/.open-radio-launcher-linux-net.0123456789abcdef-00000001",
        "/usr/local/libexec/.open-radio-0123456789abcdef-0000",
        "/usr/local/sbin/.open-radio-restore-4",
        "/etc/sudoers.d/.open-radio-linux-net.0123456789abcdef-00000001",
    ];
    for path in left {
        fs.put(Path::new(path), b"part").unwrap();
    }
    fs.create_symlink(
        Path::new("generations/none"),
        &state(".open-radio-0123456789abcdef01234567"),
    )
    .unwrap();
    let kept = Path::new("/usr/local/libexec/.another-tool");
    fs.put(kept, b"not ours").unwrap();
    installer_owns(&fs, Path::new("/"));
    // A directory of the temporaries' name is refused, for a person.
    let directory = Path::new("/usr/local/sbin/.open-radio-directory");
    fs.create_dir(directory).unwrap();
    let refused = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert_eq!(
        refused,
        "/usr/local/sbin/.open-radio-directory is a directory named as the fixture \
         installer's temporaries: remove it"
    );
    fs.remove_dir(directory).unwrap();
    assert_eq!(
        passing_apply(&fs, &bundle).state,
        InstallState::SoftwareVerified
    );
    for path in left {
        assert_eq!(fs.kind(Path::new(path)).unwrap(), None, "{path}");
    }
    assert_eq!(
        fs.symlink_metadata(&state(".open-radio-0123456789abcdef01234567"))
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::NotFound)
    );
    assert_eq!(fs.read(kept).unwrap(), b"not ours");
}

#[test]
fn receipt_failure_after_commit_preserves_truth_and_next_apply_writes_it() {
    let fs = system();
    let (bundle, expected) = make_bundle(&fs, Provider::LinuxNet, "receipt");
    let mut effects = TestEffects::passing(&fs);
    effects.refuse_receipt = true;
    let result = test_apply(&fs, &bundle, &mut effects);
    assert_eq!(result.state, InstallState::RecoveryRequired);
    assert!(
        result
            .primary_error
            .as_deref()
            .is_some_and(|error| error.contains("Permission denied")),
        "{:?}",
        result.primary_error
    );
    assert_eq!(
        current(&fs),
        PathBuf::from("generations").join(&expected.generation)
    );
    assert_eq!(fs.kind(&state("receipt.json")).unwrap(), None);
    assert!(admit(&fs).is_err());

    fs.heal();
    let recovered = passing_apply(&fs, &bundle);
    assert_eq!(recovered.state, InstallState::SoftwareVerified);
    assert_eq!(fs.kind(&state("receipt.json")).unwrap(), Some(Kind::File));
    assert!(admit(&fs).is_ok());
}

#[test]
fn a_generation_an_earlier_run_left_is_written_again_and_an_error_removes_its_part() {
    let fs = system();
    let (bundle, expected) = make_bundle(&fs, Provider::LinuxNet, "left");
    let generation = state("generations").join(&expected.generation);
    // An import that fails removes the generation it began.
    fs.fail(Operation::CreateNew, Fault::Refuse(Errno::NOSPC));
    assert!(try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs)).is_err());
    fs.heal();
    assert_eq!(fs.kind(&generation).unwrap(), None);
    // One a cut run left, writable and partial, is removed and written
    // again.
    passing_apply(&fs, &bundle);
    let (other, _) = make_bundle(&fs, Provider::LinuxNet, "other");
    passing_apply(&fs, &other);
    fs.set_mode(&generation, 0o700).unwrap();
    fs.remove_file(&generation.join("sudoers.policy")).unwrap();
    fs.put(&generation.join("left-over"), b"part").unwrap();
    assert_eq!(
        passing_apply(&fs, &bundle).state,
        InstallState::SoftwareVerified
    );
    assert_eq!(fs.metadata(&generation).unwrap().mode, 0o555);
    assert_eq!(fs.kind(&generation.join("left-over")).unwrap(), None);
    assert!(admit(&fs).is_ok());
}

#[test]
fn source_replacement_symlink_and_partial_installation_are_rejected() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "source");
    fs.put(&bundle.path.join("artifacts/open-radio-net"), b"replaced")
        .unwrap();
    let error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("changed after preparation"), "{error}");

    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "symlink");
    let original = bundle.path.join("artifacts/open-radio-net");
    fs.remove_file(&original).unwrap();
    fs.put(Path::new("/bin/true"), b"a program of the host")
        .unwrap();
    fs.create_symlink(Path::new("/bin/true"), &original)
        .unwrap();
    let error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("symbolic links"), "{error}");

    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "partial");
    fs.put(Path::new("/usr/local/sbin/open-radio-net"), b"unmanaged")
        .unwrap();
    assert!(try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs)).is_err());
}

#[test]
fn manifest_traversal_operator_mismatch_and_writable_bundle_are_rejected() {
    let fs = system();
    let (bundle_path, mut bundle) = make_bundle(&fs, Provider::LinuxNet, "manifest");
    bundle.artifacts[0].target = PathBuf::from("/usr/local/libexec/../escape");
    bundle.generation = bundle_hash(&bundle);
    fs.put(
        &bundle_path.path.join("bundle.json"),
        &serde_json::to_vec(&bundle).unwrap(),
    )
    .unwrap();
    let error = try_apply(&fs, &bundle_path, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("unexpected artifact declaration"), "{error}");

    let fs = system();
    let (bundle_path, _) = make_bundle(&fs, Provider::LinuxNet, "operator");
    let error = try_apply(
        &fs,
        &bundle_path,
        "another_operator",
        &mut TestEffects::passing(&fs),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("provider contract is invalid"), "{error}");
    for (path, mode, refusal) in [
        (bundle_path.path.clone(), 0o777, "bundle directory"),
        (
            bundle_path.path.join("bundle.json"),
            0o666,
            "bundle manifest",
        ),
        (
            bundle_path.path.join("artifacts"),
            0o775,
            "artifact directory",
        ),
    ] {
        let before = fs.metadata(&path).unwrap().mode;
        fs.set_mode(&path, mode).unwrap();
        let error = try_apply(&fs, &bundle_path, OPERATOR, &mut TestEffects::passing(&fs))
            .unwrap_err()
            .to_string();
        assert!(error.contains(refusal), "{refusal}: {error}");
        fs.set_mode(&path, before).unwrap();
    }
    // Another user's bundle is refused, however safe its modes.
    fs.set_owner(&bundle_path.path, 1001, 1001).unwrap();
    let error = try_apply(&fs, &bundle_path, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("owned by the operator"), "{error}");
}

#[test]
fn unmanaged_installation_requires_explicit_recovery_without_replacing_files() {
    let fs = system();
    let stable = Path::new("/usr/local/sbin/open-radio-net");
    fs.put(stable, b"unmanaged helper").unwrap();
    fs.set_mode(stable, 0o555).unwrap();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "new");
    let error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs)).unwrap_err();
    assert!(error.to_string().contains("unmanaged fixture file"));
    assert_eq!(fs.read(stable).unwrap(), b"unmanaged helper");
    assert_eq!(fs.kind(&state("current")).unwrap(), None);
}

#[test]
fn an_active_session_or_another_installation_refuses_an_upgrade() {
    let fs = system();
    let (net_bundle, installed) = make_bundle(&fs, Provider::LinuxNet, "net");
    passing_apply(&fs, &net_bundle);
    let (upgrade, _) = make_bundle(&fs, Provider::LinuxNet, "upgrade");
    for (busy, refusal) in [
        (state("session.lock"), "active HIL session"),
        (
            PathBuf::from("/var/lib/open-radio/fixture/install.lock"),
            "another fixture installation",
        ),
    ] {
        let mut effects = TestEffects::passing(&fs);
        effects.busy = vec![busy];
        let before = written(&fs);
        let error = try_apply(&fs, &upgrade, OPERATOR, &mut effects)
            .unwrap_err()
            .to_string();
        assert!(error.contains(refusal), "{error}");
        // Nothing past the layout's directories, already there, is touched.
        assert_eq!(written(&fs), before, "{refusal}");
        assert!(effects.calls.is_empty(), "{refusal}: {:?}", effects.calls);
        assert_eq!(
            current(&fs),
            PathBuf::from("generations").join(&installed.generation)
        );
    }
}

#[test]
fn missing_launcher_is_incomplete_not_an_implicit_upgrade_path() {
    let fs = system();
    let (first, _) = make_bundle(&fs, Provider::LinuxNet, "installed");
    passing_apply(&fs, &first);
    let launcher = Path::new("/usr/local/libexec/open-radio-net-launcher");
    fs.remove_file(launcher).unwrap();
    let (upgrade, _) = make_bundle(&fs, Provider::LinuxNet, "new");
    let error = try_apply(&fs, &upgrade, OPERATOR, &mut TestEffects::passing(&fs)).unwrap_err();
    assert!(error.to_string().contains("partial or inconsistent"));
    assert_eq!(fs.kind(launcher).unwrap(), None);
}

#[test]
fn writable_or_symlinked_destination_and_writable_active_generation_are_rejected() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "paths");
    fs.set_mode(Path::new(STATE), 0o777).unwrap();
    assert!(try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs)).is_err());
    fs.set_mode(Path::new(STATE), 0o755).unwrap();

    let destination = Path::new("/usr/local/libexec");
    fs.remove_dir(destination).unwrap();
    fs.create_symlink(Path::new("/etc"), destination).unwrap();
    let error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("symlink"), "{error}");

    // A destination another user owns is refused.
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "owner");
    fs.set_owner(Path::new("/usr/local/sbin"), OPERATOR_UID, 0)
        .unwrap();
    let error = try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("not securely owned"), "{error}");

    let fs = system();
    let (bundle, expected) = make_bundle(&fs, Provider::LinuxNet, "active-mode");
    let result = passing_apply(&fs, &bundle);
    assert_eq!(result.state, InstallState::SoftwareVerified);
    fs.set_mode(&state("generations").join(expected.generation), 0o777)
        .unwrap();
    assert!(try_apply(&fs, &bundle, OPERATOR, &mut TestEffects::passing(&fs)).is_err());
}

#[test]
fn installed_provider_leases_survive_modeled_run_cleanup() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "persistent-lease");
    let mut effects = TestEffects::passing(&fs);
    let result = test_apply(&fs, &bundle, &mut effects);
    assert_eq!(result.state, InstallState::SoftwareVerified);
    // The leases live with the installation, not in the volatile `/run`.
    for (lease, _) in &effects.locked {
        assert!(
            lease.starts_with("/var/lib/open-radio/fixture"),
            "{lease:?}"
        );
    }

    let volatile = Path::new("/run/unrelated-volatile-state/boot-volatile");
    fs.put(volatile, b"modeled volatile state").unwrap();
    fs.remove_file(volatile).unwrap();
    fs.remove_dir(volatile.parent().unwrap()).unwrap();

    let mut leases = Vec::new();
    let (_, committed) = admit_at(&fs, Provider::LinuxNet, INSTALLER.0, INSTALLER.1, |lease| {
        leases.push(lease.to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(leases, [state("session.lock")]);
    assert_eq!(
        fs.kind(
            &committed
                .artifact(&fs, ArtifactRole::NetworkHelper)
                .unwrap()
        )
        .unwrap(),
        Some(Kind::File)
    );

    let (upgrade, _) = make_bundle(&fs, Provider::LinuxNet, "after-run-cleanup");
    let result = passing_apply(&fs, &upgrade);
    assert_eq!(result.state, InstallState::SoftwareVerified);
    assert_eq!(
        fs.kind(Path::new("/run/unrelated-volatile-state")).unwrap(),
        None
    );
}

/// An open lock or lease file, as its `fstat` answers.
fn lock_metadata(mode: u32) -> Metadata {
    Metadata {
        kind: Kind::File,
        len: 0,
        mode,
        uid: 0,
        gid: 0,
    }
}

#[test]
fn a_lock_file_of_another_type_owner_or_mode_is_refused() {
    let path = Path::new("/var/lib/open-radio/fixture/install.lock");
    let lock = LockFile {
        mode: 0o600,
        uid: 0,
        gid: 0,
    };
    assert!(lock_file(&lock_metadata(0o600), path, lock).is_ok());
    for (metadata, why) in [
        (lock_metadata(0o666), "mode"),
        (lock_metadata(0o644), "mode"),
        (
            Metadata {
                uid: OPERATOR_UID,
                ..lock_metadata(0o600)
            },
            "user",
        ),
        (
            Metadata {
                gid: OPERATOR_UID,
                ..lock_metadata(0o600)
            },
            "group",
        ),
        (
            Metadata {
                kind: Kind::Directory,
                ..lock_metadata(0o600)
            },
            "kind",
        ),
    ] {
        let error = lock_file(&metadata, path, lock).unwrap_err().to_string();
        assert!(
            error.contains("unsafe ownership or mode") && error.contains("install.lock"),
            "{why}: {error}"
        );
    }
}

#[test]
fn only_a_lock_file_this_open_created_takes_the_locks_mode() {
    let path = Path::new("/var/lib/open-radio/fixture/install.lock");
    let lock = LockFile {
        mode: 0o644,
        uid: 0,
        gid: 0,
    };
    let fstat = |fs: &Memory| {
        let fs = fs.clone();
        move || fs.metadata(path)
    };
    // Created under a narrower umask, it is given the lock's mode.
    let fs = Memory::new();
    fs.put(path, b"").unwrap();
    fs.set_mode(path, 0o600).unwrap();
    let before = fs.asked(Operation::SetMode).len();
    settle_lock(&fs, path, lock, Opened::Created, fstat(&fs)).unwrap();
    assert_eq!(fs.metadata(path).unwrap().mode, 0o644);
    assert_eq!(fs.asked(Operation::SetMode)[before..], [path]);
    // One that was there keeps its mode, and is refused for it.
    let fs = Memory::new();
    fs.put(path, b"").unwrap();
    fs.set_mode(path, 0o666).unwrap();
    let before = fs.asked(Operation::SetMode).len();
    let error = settle_lock(&fs, path, lock, Opened::Existing, fstat(&fs))
        .unwrap_err()
        .to_string();
    assert!(error.contains("unsafe ownership or mode"), "{error}");
    assert_eq!(fs.metadata(path).unwrap().mode, 0o666);
    assert_eq!(fs.asked(Operation::SetMode).len(), before);
    // A refused chmod is the answer, and no fstat follows it.
    let fs = Memory::new();
    fs.put(path, b"").unwrap();
    fs.fail(Operation::SetMode, Fault::Refuse(Errno::PERM));
    let error = settle_lock(&fs, path, lock, Opened::Created, || {
        panic!("no fstat after a refused chmod")
    })
    .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<io::Error>()
            .map(io::Error::raw_os_error),
        Some(Some(Errno::PERM.raw_os_error()))
    );
}

#[test]
fn admission_rejects_unsafe_persistent_lease_and_parent_metadata() {
    // The open lease: a regular file of root's, mode 0644.
    assert!(lease_file(&lock_metadata(0o644), Provider::LinuxNet, 0, 0).is_ok());
    for metadata in [
        lock_metadata(0o666),
        lock_metadata(0o600),
        Metadata {
            kind: Kind::Directory,
            ..lock_metadata(0o644)
        },
        Metadata {
            uid: OPERATOR_UID,
            ..lock_metadata(0o644)
        },
        Metadata {
            gid: OPERATOR_UID,
            ..lock_metadata(0o644)
        },
    ] {
        let error = lease_file(&metadata, Provider::LinuxNet, 0, 0)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unsafe ownership or mode"), "{error}");
    }
    // A lease an installation holds is refused until it is given back.
    assert_eq!(granted(Some(7), Provider::LinuxNet).unwrap(), 7);
    let error = granted(None::<()>, Provider::LinuxNet)
        .unwrap_err()
        .to_string();
    assert!(error.contains("is being updated"), "{error}");

    // The directories above the lease, before it is opened.
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "unsafe");
    passing_apply(&fs, &bundle);
    for directory in [STATE, "/var/lib/open-radio/fixture"] {
        fs.set_mode(Path::new(directory), 0o777).unwrap();
        let mut opened = false;
        let error = admit_at(&fs, Provider::LinuxNet, INSTALLER.0, INSTALLER.1, |_| {
            opened = true;
            Ok(())
        })
        .err()
        .unwrap()
        .to_string();
        assert!(!opened, "{directory}");
        assert!(error.contains("unsafe type, ownership or mode"), "{error}");
        fs.set_mode(Path::new(directory), 0o755).unwrap();
    }
    // The lease's own refusal ends the admission.
    let error = admit_at(
        &fs,
        Provider::LinuxNet,
        INSTALLER.0,
        INSTALLER.1,
        |_| -> crate::Result<()> { Err("no lease".into()) },
    )
    .err()
    .unwrap()
    .to_string();
    assert_eq!(error, "no lease");
    assert!(admit(&fs).is_ok());
}

#[test]
fn admission_rejects_pending_or_invalid_committed_state_without_fallback() {
    fn installed_root() -> Memory {
        let fs = system();
        let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "state");
        passing_apply(&fs, &bundle);
        fs
    }

    let fs = installed_root();
    fs.remove_file(&state("current")).unwrap();
    assert!(admit(&fs).is_err());

    let fs = installed_root();
    fs.remove_file(&state("current")).unwrap();
    fs.put(&state("current"), b"generations/not-a-selector")
        .unwrap();
    assert!(admit(&fs).is_err());

    let fs = installed_root();
    fs.remove_file(&state("receipt.json")).unwrap();
    let error = admit(&fs).err().unwrap().to_string();
    assert!(error.contains("recovery-required"), "{error}");

    let fs = installed_root();
    fs.put(&state("receipt.json"), b"{}\n").unwrap();
    assert!(admit(&fs).is_err());

    let fs = installed_root();
    fs.set_owner(&state("receipt.json"), OPERATOR_UID, OPERATOR_UID)
        .unwrap();
    assert!(admit(&fs).is_err());
}

#[test]
fn policy_never_grants_installer_or_runner() {
    let fs = system();
    let (_, bundle) = make_bundle(&fs, Provider::LinuxNet, "policy");
    let policy = String::from_utf8(policy_bytes(&bundle).unwrap()).unwrap();
    assert!(!policy.contains("fixture-install"));
    assert!(!policy.contains("cargo"));
    assert!(!policy.contains("hil-runner"));
    assert!(policy.contains("/usr/local/sbin/open-radio-net client-dhcp\n"));
    assert!(!policy.contains("/usr/local/libexec/open-radio-net-client"));
    assert!(!policy.contains("/usr/local/libexec/open-radio-udhcpc"));
}

#[test]
fn station_runtime_and_dhcp_provenance_are_admitted_by_their_generation_bytes() {
    let fs = system();
    let (bundle, _) = make_bundle(&fs, Provider::LinuxNet, "station");
    passing_apply(&fs, &bundle);
    let lease = admit(&fs).expect("valid station artifact fixture");
    for role in [
        ArtifactRole::NetworkClient,
        ArtifactRole::Udhcpc,
        ArtifactRole::UdhcpcProvenance,
    ] {
        let path = lease
            .artifact(&fs, role)
            .expect("valid station artifact fixture");
        let original = fs.read(&path).expect("valid station artifact fixture");
        fs.put(&path, b"changed artifact").unwrap();
        assert!(lease.artifact(&fs, role).is_err());
        fs.put(&path, &original).unwrap();
        assert!(lease.artifact(&fs, role).is_ok());
        let mode = fs.metadata(&path).unwrap().mode;
        fs.set_mode(&path, 0o755).unwrap();
        assert!(lease.artifact(&fs, role).is_err());
        fs.set_mode(&path, mode).unwrap();
        assert!(lease.artifact(&fs, role).is_ok());
    }
}

#[test]
fn only_a_root_owned_hostapd_pid_file_names_the_running_hostapd() {
    let root = Metadata {
        kind: Kind::File,
        len: 5,
        mode: 0o644,
        uid: 0,
        gid: 0,
    };
    assert!(hostapd_pid_file(&root).is_ok());
    for metadata in [
        Metadata {
            mode: 0o664,
            ..root
        },
        Metadata {
            mode: 0o646,
            ..root
        },
        Metadata {
            uid: OPERATOR_UID,
            ..root
        },
        Metadata {
            gid: OPERATOR_UID,
            ..root
        },
        Metadata {
            kind: Kind::Other,
            ..root
        },
    ] {
        let error = hostapd_pid_file(&metadata).unwrap_err().to_string();
        assert!(error.contains("unsafe ownership or mode"), "{error}");
    }
    assert_eq!(hostapd_pid(b"4242\n").unwrap(), 4242);
    for text in [&b""[..], b"four", b"-1", b"4242 4243", b"\xff42"] {
        let error = hostapd_pid(text).unwrap_err().to_string();
        assert!(error.contains("malformed"), "{text:?}: {error}");
    }
    assert!(hostapd_idle(false).is_ok());
    let error = hostapd_idle(true).unwrap_err().to_string();
    assert!(error.contains("running hostapd"), "{error}");
}

#[test]
fn only_a_root_owned_visudo_nobody_else_writes_validates_the_policy() {
    let visudo = Metadata {
        kind: Kind::File,
        len: 1,
        mode: 0o755,
        uid: 0,
        gid: 0,
    };
    assert!(trusted_visudo(&visudo).is_ok());
    for metadata in [
        Metadata {
            mode: 0o775,
            ..visudo
        },
        Metadata {
            mode: 0o757,
            ..visudo
        },
        Metadata {
            uid: OPERATOR_UID,
            ..visudo
        },
        Metadata {
            gid: OPERATOR_UID,
            ..visudo
        },
        Metadata {
            kind: Kind::Directory,
            ..visudo
        },
    ] {
        assert!(trusted_visudo(&metadata).is_err(), "{metadata:?}");
    }
}
