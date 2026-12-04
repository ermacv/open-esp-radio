//! Fail-closed operational admission for one committed provider generation.

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::{
        fs::{File, OpenOptions},
        os::unix::fs::OpenOptionsExt as _,
        path::{Component, Path, PathBuf},
    };

    use oer_tools_os_durable::{FileSystem, Host, Kind, Metadata};

    use crate::{
        ArtifactRole, InstallResult, InstallState, Provider, RECEIPT_SCHEMA, Result,
        transaction::linux::{Layout, refuse_unproven, unproven},
    };

    pub struct OperationalLease {
        /// The installation lease's shared lock, released when the lease
        /// drops; the launcher hands its descriptor to the helper it executes.
        lock: oer_tools_os_process::lock::FileLock,
        committed: Committed,
    }

    /// The committed generation admission found under the lease.
    pub(crate) struct Committed {
        expected_uid: u32,
        expected_gid: u32,
        generation: PathBuf,
        receipt: InstallResult,
    }

    impl OperationalLease {
        /// The committed artifact of `role`, admitted by its bytes.
        pub fn artifact(&self, role: ArtifactRole) -> Result<PathBuf> {
            self.committed.artifact(&Host, role)
        }

        pub(crate) fn file(&self) -> &File {
            self.lock.file()
        }

        pub fn generation(&self) -> &Path {
            &self.committed.generation
        }
    }

    impl Committed {
        /// The artifact of `role` in `fs`, admitted by its name, mode,
        /// type, owner, size and digest.
        pub(crate) fn artifact(&self, fs: &dyn FileSystem, role: ArtifactRole) -> Result<PathBuf> {
            let artifact = self
                .receipt
                .artifacts
                .iter()
                .find(|artifact| artifact.role == role)
                .ok_or_else(|| format!("committed generation has no {role:?} artifact"))?;
            let expected_name = match role {
                ArtifactRole::NetworkLauncher => "open-radio-net-launcher",
                ArtifactRole::NetworkHelper => "open-radio-net",
                ArtifactRole::NetworkClient => "open-radio-net-client",
                ArtifactRole::Udhcpc => "udhcpc",
                ArtifactRole::UdhcpcProvenance => "udhcpc-provenance.json",
                ArtifactRole::ProbeLauncher => "open-radio-probe-launcher",
                ArtifactRole::ProbeHelper => "open-radio-probe",
                ArtifactRole::Hostapd => "open-radio-hostapd",
                ArtifactRole::HostapdProvenance => "open-radio-hostapd.json",
            };
            if artifact.file_name != expected_name {
                return Err(format!(
                    "recovery-required: committed {role:?} artifact has an unexpected name"
                )
                .into());
            }
            let expected_mode = if matches!(
                role,
                ArtifactRole::HostapdProvenance | ArtifactRole::UdhcpcProvenance
            ) {
                0o444
            } else {
                0o555
            };
            if artifact.mode != expected_mode {
                return Err(format!(
                    "recovery-required: committed {role:?} artifact has an unexpected mode"
                )
                .into());
            }
            let path = self.generation.join(&artifact.file_name);
            require_file(
                fs,
                &path,
                artifact.mode,
                self.expected_uid,
                self.expected_gid,
            )?;
            let bytes = fs.read(&path)?;
            if bytes.len() as u64 != artifact.size_bytes
                || oer_tools_os_durable::sha256_bytes(&bytes) != artifact.sha256
            {
                return Err(format!(
                    "recovery-required: committed artifact identity differs at {}",
                    path.display()
                )
                .into());
            }
            Ok(path)
        }
    }

    pub fn admit_system(provider: Provider) -> Result<OperationalLease> {
        let (lock, committed) = admit_at(&Host, provider, 0, 0, |path| {
            held_lease(path, provider, 0, 0)
        })?;
        Ok(OperationalLease { lock, committed })
    }

    /// The shared lock of `provider`'s lease file `lease_path` on the host,
    /// owned by `uid` and `gid`: the thin line of the open (`O_NOFOLLOW`)
    /// and the lock, whose answers [`lease_file`] and [`granted`] decide.
    fn held_lease(
        lease_path: &Path,
        provider: Provider,
        uid: u32,
        gid: u32,
    ) -> Result<oer_tools_os_process::lock::FileLock> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(lease_path)
            .map_err(|error| unopened_lease(provider, lease_path, &error))?;
        lease_file(&Metadata::of(&file.metadata()?), provider, uid, gid)?;
        granted(
            oer_tools_os_process::lock::FileLock::try_lock(
                file,
                lease_path,
                oer_tools_os_process::lock::Mode::Shared,
                oer_tools_os_process::lock::Moved::Fixed,
            )?,
            provider,
        )
    }

    /// The refusal of a lease file that cannot be opened.
    fn unopened_lease(
        provider: Provider,
        lease_path: &Path,
        error: &std::io::Error,
    ) -> Box<dyn std::error::Error + Send + Sync> {
        format!(
            "fixture provider {provider} has no safe persistent installation lease at {} ({error}); reinstall it with cargo stand fixture install --provider {provider}",
            lease_path.display()
        )
        .into()
    }

    /// The open lease file, whose file is `metadata`: a regular file of
    /// `uid` and `gid`, mode 0644.
    pub(crate) fn lease_file(
        metadata: &Metadata,
        provider: Provider,
        uid: u32,
        gid: u32,
    ) -> Result<()> {
        if metadata.kind != Kind::File
            || metadata.uid != uid
            || metadata.gid != gid
            || metadata.mode & 0o777 != 0o644
        {
            return Err(format!(
                "fixture provider {provider} installation lease has unsafe ownership or mode"
            )
            .into());
        }
        Ok(())
    }

    /// The lease's lock, or the refusal while an installation holds it.
    pub(crate) fn granted<L>(lock: Option<L>, provider: Provider) -> Result<L> {
        lock.ok_or_else(|| format!("fixture provider {provider} is being updated").into())
    }

    /// `provider`'s committed generation in `fs`, owned by `expected_uid`
    /// and `expected_gid`, admitted under the lease that `lease` takes of
    /// the lease file's path, once the directories above it are safe.
    pub(crate) fn admit_at<L>(
        fs: &dyn FileSystem,
        provider: Provider,
        expected_uid: u32,
        expected_gid: u32,
        lease: impl FnOnce(&Path) -> Result<L>,
    ) -> Result<(L, Committed)> {
        let fixture_root = PathBuf::from("/var/lib/open-radio/fixture");
        let state_root = fixture_root.join(provider.as_str());
        require_directory(fs, &fixture_root, 0o755, expected_uid, expected_gid)?;
        require_directory(fs, &state_root, 0o755, expected_uid, expected_gid)?;

        let lock = lease(&state_root.join("session.lock"))?;

        let generations = state_root.join("generations");
        require_directory(fs, &generations, 0o755, expected_uid, expected_gid)?;
        let generation_name = read_current(fs, &state_root.join("current"), provider)?;
        if generation_name.len() != 64
            || !generation_name
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err("recovery-required: selected generation identity is invalid".into());
        }
        let generation = generations.join(&generation_name);
        require_directory(fs, &generation, 0o555, expected_uid, expected_gid)?;

        let receipt_path = state_root.join("receipt.json");
        // A run cut after its commit leaves the receipt missing or of
        // another generation: an apply of any bundle writes it again.
        require_file(fs, &receipt_path, 0o444, expected_uid, expected_gid)
            .map_err(|error| format!("{error}; {}", apply_any(provider)))?;
        let receipt: InstallResult =
            serde_json::from_slice(&fs.read(&receipt_path)?).map_err(|error| {
                format!(
                    "recovery-required: invalid provider receipt: {error}; {}",
                    apply_any(provider)
                )
            })?;
        if receipt.schema != RECEIPT_SCHEMA
            || receipt.provider != provider
            || receipt.generation != generation_name
            || receipt.state != InstallState::SoftwareVerified
            || !receipt.activation_committed
            || !receipt.software_verified
            || receipt.primary_error.is_some()
            || receipt.recovery_error.is_some()
        {
            return Err(format!(
                "recovery-required: provider {provider} receipt does not prove the selected committed generation; {}",
                apply_any(provider)
            )
            .into());
        }
        // A run cut before its commit leaves the receipt's generation
        // selected beside stable paths or a policy of another: each is
        // named with its remedy. The layout's `visudo` is not used here.
        let layout = Layout::of(provider, PathBuf::new(), expected_uid, expected_gid);
        unproven(fs, &layout, provider, Some((&generation_name, &receipt)))
            .and_then(|unproven| refuse_unproven(provider, unproven))
            .map_err(|error| format!("recovery-required: {error}"))?;

        Ok((
            lock,
            Committed {
                expected_uid,
                expected_gid,
                generation,
                receipt,
            },
        ))
    }

    /// What admission's refusal of an installation a run left cut says to
    /// do: an apply, which writes the receipt of the generation `current`
    /// names again first, or names what a person must remove.
    fn apply_any(provider: Provider) -> String {
        format!(
            "apply a bundle with `cargo stand fixture install --provider {provider}`, which \
             writes the installed generation's receipt again first"
        )
    }

    fn read_current(fs: &dyn FileSystem, path: &Path, provider: Provider) -> Result<String> {
        let metadata = fs.symlink_metadata(path).map_err(|error| {
            format!(
                "recovery-required: provider generation selector is unavailable at {}: {error}; \
                 run `cargo stand fixture install --provider {provider}`",
                path.display()
            )
        })?;
        if metadata.kind != Kind::Link {
            return Err("recovery-required: provider generation selector is not a symlink".into());
        }
        let target = fs.read_link(path)?;
        let mut components = target.components();
        if components.next() != Some(Component::Normal("generations".as_ref())) {
            return Err(
                "recovery-required: provider generation selector has an unexpected target".into(),
            );
        }
        let Some(Component::Normal(generation)) = components.next() else {
            return Err("recovery-required: provider generation selector has no generation".into());
        };
        if components.next().is_some() {
            return Err(
                "recovery-required: provider generation selector escapes generations".into(),
            );
        }
        Ok(generation
            .to_str()
            .ok_or("recovery-required: provider generation is not UTF-8")?
            .to_owned())
    }

    fn require_directory(
        fs: &dyn FileSystem,
        path: &Path,
        mode: u32,
        uid: u32,
        gid: u32,
    ) -> Result<()> {
        let metadata = fs.symlink_metadata(path).map_err(|error| {
            format!(
                "recovery-required: cannot inspect installation directory {}: {error}",
                path.display()
            )
        })?;
        if metadata.kind != Kind::Directory
            || metadata.uid != uid
            || metadata.gid != gid
            || metadata.mode & 0o777 != mode
            || metadata.mode & 0o022 != 0
        {
            return Err(format!(
                "recovery-required: installation directory has unsafe type, ownership or mode: {}",
                path.display()
            )
            .into());
        }
        Ok(())
    }

    fn require_file(fs: &dyn FileSystem, path: &Path, mode: u32, uid: u32, gid: u32) -> Result<()> {
        let metadata = fs.symlink_metadata(path).map_err(|error| {
            format!(
                "recovery-required: cannot inspect installed file {}: {error}",
                path.display()
            )
        })?;
        if metadata.kind != Kind::File
            || metadata.uid != uid
            || metadata.gid != gid
            || metadata.mode & 0o777 != mode
        {
            return Err(format!(
                "recovery-required: installed file has unsafe type, ownership or mode: {}",
                path.display()
            )
            .into());
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use linux::{OperationalLease, admit_system};

#[cfg(not(target_os = "linux"))]
pub struct OperationalLease;

#[cfg(not(target_os = "linux"))]
pub fn admit_system(_provider: crate::Provider) -> crate::Result<OperationalLease> {
    Err("Linux fixture software admission requires Linux".into())
}
