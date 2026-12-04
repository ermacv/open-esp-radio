use std::path::Path;

use super::{InstallResult, Provider};
use crate::Result;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExistingInstallation {
    Fresh,
    Versioned(String),
}

// Installation uses one persisted journal and immutable, root-owned generations.
// Publishing `current` is the commit point. Stable operational entry points
// trampoline through fixed launchers, which select `current` only after shared
// admission; auxiliary stable paths still resolve through it. Failures before
// the commit restore the previous entries and policy; failures after it either
// verify the new generation, roll back, or retain the journal as an explicit
// recovery-required state. The next apply recovers that journal before starting
// new work, and the previous generation is not removed.
#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::{
        fs::{File, OpenOptions},
        io::Read,
        os::{fd::AsFd, unix::fs::OpenOptionsExt as _},
        path::{Component, Path, PathBuf},
    };

    use oer_tools_os_durable::{FileSystem, Host, Kind, Metadata};
    use rustix::fs::{Mode, OFlags};
    use serde::{Deserialize, Serialize};
    use sha2::{Digest as _, Sha256};

    use super::{ExistingInstallation, InstallResult, Provider, Result};
    use crate::{
        Artifact, BUNDLE_SCHEMA, Bundle, InstallState, RECEIPT_SCHEMA,
        model::validate_adapters,
        prepare::{Helper, require_capabilities, validate_operator},
    };

    const JOURNAL_SCHEMA: u32 = 1;
    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

    #[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
    enum Phase {
        Imported,
        LinksPrepared,
        PolicyPublished,
        Activated,
    }

    #[derive(Clone, Debug, Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Journal {
        schema: u32,
        provider: Provider,
        transaction: String,
        bundle: Bundle,
        previous_generation: Option<String>,
        previous_current: Option<String>,
        phase: Phase,
        stable_backups: Vec<FileBackup>,
        policy_backup: FileBackup,
    }

    #[derive(Clone, Debug, Deserialize, Serialize)]
    #[serde(rename_all = "kebab-case", tag = "kind", content = "value")]
    enum FileBackup {
        Absent,
        Regular { name: String, mode: u32 },
        Symlink { target: PathBuf },
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum Stage {
        Imported,
        LinksPrepared,
        CandidateValidated,
        PolicyPublished,
        Activated,
        SoftwareVerified,
        Receipt,
        Rollback,
    }

    /// What an installation asks of the system beside its files: the
    /// locks, the policy's validation by `visudo`, the helpers' answers and
    /// whether the provider is idle.
    pub(crate) trait Effects {
        /// A lock held until [`Held::release`].
        type Lock: Held;

        /// The exclusive lock of the lock file `path`, made with `file`'s
        /// mode where it is missing; `None` while another holds it.
        fn lock(&mut self, path: &Path, file: LockFile) -> Result<Option<Self::Lock>>;

        fn checkpoint(&mut self, _stage: Stage) -> Result<()> {
            Ok(())
        }

        fn validate_candidate(&mut self, layout: &Layout, candidate: &Path) -> Result<()>;
        fn validate_effective(&mut self, layout: &Layout) -> Result<()>;
        fn verify_capabilities(&mut self, helper: &Path, expected: &str) -> Result<()>;
        fn require_provider_idle(&mut self, _provider: Provider) -> Result<()> {
            Ok(())
        }
    }

    /// The owner and mode a lock file must have.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) struct LockFile {
        pub(crate) mode: u32,
        pub(crate) uid: u32,
        pub(crate) gid: u32,
    }

    /// A held lock.
    pub(crate) trait Held {
        /// Give the lock back, answering the unlock's failure.
        fn release(self) -> Result<()>;
    }

    impl Held for oer_tools_os_process::lock::FileLock {
        fn release(self) -> Result<()> {
            Ok(oer_tools_os_process::lock::FileLock::release(self)?)
        }
    }

    /// The effects on the system; `visudo` and the helpers start under
    /// `parent`.
    struct RuntimeEffects {
        parent: oer_tools_os_process::Parent,
    }

    impl Effects for RuntimeEffects {
        type Lock = oer_tools_os_process::lock::FileLock;

        fn lock(&mut self, path: &Path, file: LockFile) -> Result<Option<Self::Lock>> {
            let (open, opened) = open_lock(path, file.mode)?;
            settle_lock(&Host, path, file, opened, || {
                Ok(Metadata::of(&open.metadata()?))
            })?;
            Ok(oer_tools_os_process::lock::FileLock::try_lock(
                open,
                path,
                oer_tools_os_process::lock::Mode::Exclusive,
                oer_tools_os_process::lock::Moved::Fixed,
            )?)
        }

        fn validate_candidate(&mut self, layout: &Layout, candidate: &Path) -> Result<()> {
            let composite = layout.state_root.join("candidate-policy");
            let policy = format!(
                "@include {}\n@include {}\n",
                layout.sudoers_main.display(),
                candidate.display()
            );
            atomic_write(
                &Host,
                &composite,
                policy.as_bytes(),
                0o400,
                layout.expected_uid,
                layout.expected_gid,
            )?;
            let result = run_visudo(self.parent, layout, &["-c", "-f"], Some(&composite));
            let _ = Host.remove_file(&composite);
            result
        }

        fn validate_effective(&mut self, layout: &Layout) -> Result<()> {
            run_visudo(self.parent, layout, &["-c"], None)
        }

        fn verify_capabilities(&mut self, helper: &Path, expected: &str) -> Result<()> {
            require_capabilities(self.parent, Helper::Installed, helper, expected)
        }

        fn require_provider_idle(&mut self, provider: Provider) -> Result<()> {
            if provider != Provider::LinuxNet {
                return Ok(());
            }
            let path = Path::new("/run/open-radio-hostapd.pid");
            let mut file = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
                .open(path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            hostapd_pid_file(&Metadata::of(&file.metadata()?))?;
            let mut text = Vec::new();
            file.read_to_end(&mut text)?;
            let pid = hostapd_pid(&text)?;
            let running = PathBuf::from("/proc").join(pid.to_string()).exists();
            hostapd_idle(running)
        }
    }

    /// The open hostapd pid file, whose file is `metadata`, before it is
    /// read: a root-owned regular file nobody else writes.
    pub(crate) fn hostapd_pid_file(metadata: &Metadata) -> Result<()> {
        if metadata.kind != Kind::File
            || metadata.uid != 0
            || metadata.gid != 0
            || metadata.mode & 0o022 != 0
        {
            return Err("hostapd pid file has unsafe ownership or mode".into());
        }
        Ok(())
    }

    /// The pid the hostapd pid file's bytes `text` name: one number, in
    /// UTF-8 text.
    pub(crate) fn hostapd_pid(text: &[u8]) -> Result<u32> {
        Ok(std::str::from_utf8(text)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .ok_or("hostapd pid file is malformed")?)
    }

    /// The provider's idleness, once it is known whether its hostapd runs.
    pub(crate) fn hostapd_idle(running: bool) -> Result<()> {
        if running {
            return Err("linux-net provider still owns a running hostapd process; finish the active session before installing".into());
        }
        Ok(())
    }

    /// The prepared bundle as the installer reads it: its directory, opened
    /// from the root.
    pub(crate) trait Prepared {
        type Directory: Directory;

        /// The bundle's directory.
        fn open(&self) -> Result<Self::Directory>;
    }

    /// An open directory of the prepared bundle.
    pub(crate) trait Directory: Sized {
        /// The directory's own metadata.
        fn metadata(&self) -> Result<Metadata>;

        /// The directory `name` in this one.
        fn directory(&self, name: &str) -> Result<Self>;

        /// The file `name` in this one, open for reading.
        fn file(&self, name: &str) -> Result<Member>;
    }

    /// A file of the prepared bundle, open: its metadata and its bytes.
    pub(crate) struct Member {
        pub(crate) metadata: Metadata,
        pub(crate) bytes: Box<dyn Read>,
    }

    /// The prepared bundle at the absolute `path` on the host.
    ///
    /// The thin line to the bundle's files, without a test: every
    /// component is opened with `O_NOFOLLOW`, each relative to the
    /// directory descriptor above it (`openat`), from `/`. So no component
    /// is followed through a symbolic link, and a name renamed after its
    /// directory was opened cannot put another directory in its place. No
    /// test holds this property: a test cannot make a link on the host.
    /// It answers raw facts (each `fstat`, the bytes); every check on them
    /// is the installer's, tested on what a stand-in answers.
    struct HostBundle<'a> {
        path: &'a Path,
    }

    /// An open directory of [`HostBundle`].
    struct HostDirectory(File);

    impl Prepared for HostBundle<'_> {
        type Directory = HostDirectory;

        fn open(&self) -> Result<HostDirectory> {
            if !self.path.is_absolute() {
                return Err("prepared bundle path must be absolute".into());
            }
            Ok(HostDirectory(open_absolute_directory(self.path)?))
        }
    }

    /// The bundle's file `name` in `directory`: one name, never a path.
    fn member(directory: &impl Directory, name: &str) -> Result<Member> {
        if name.contains('/') || matches!(name, "." | "..") {
            return Err("bundle member name is not finite".into());
        }
        directory.file(name)
    }

    impl Directory for HostDirectory {
        fn metadata(&self) -> Result<Metadata> {
            Ok(Metadata::of(&self.0.metadata()?))
        }

        fn directory(&self, name: &str) -> Result<Self> {
            Ok(Self(openat(&self.0, name, DIRECTORY)?))
        }

        fn file(&self, name: &str) -> Result<Member> {
            let file = openat(
                &self.0,
                name,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            )?;
            Ok(Member {
                metadata: Metadata::of(&file.metadata()?),
                bytes: Box::new(file),
            })
        }
    }

    fn run_visudo(
        parent: oer_tools_os_process::Parent,
        layout: &Layout,
        args: &[&str],
        file: Option<&Path>,
    ) -> Result<()> {
        let mut command = oer_tools_os_process::Program::new(&layout.visudo);
        command.args(args);
        if let Some(file) = file {
            command.arg(file);
        }
        let output =
            oer_tools_os_process::output(parent, &mut command, std::time::Duration::from_secs(5))?;
        if !output.status.success() {
            return Err(format!(
                "visudo rejected fixture policy: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        Ok(())
    }

    /// `visudo`, whose file is `metadata`: a root-owned regular file
    /// nobody else writes.
    pub(crate) fn trusted_visudo(metadata: &Metadata) -> Result<()> {
        if metadata.kind != Kind::File
            || metadata.uid != 0
            || metadata.gid != 0
            || metadata.mode & 0o022 != 0
        {
            return Err("visudo has unsafe ownership or mode".into());
        }
        Ok(())
    }

    #[derive(Clone, Debug)]
    pub(crate) struct Layout {
        state_root: PathBuf,
        install_lock: PathBuf,
        sudoers_main: PathBuf,
        visudo: PathBuf,
        expected_uid: u32,
        expected_gid: u32,
    }

    impl Layout {
        fn system(provider: Provider) -> Result<Self> {
            let visudo = ["/usr/sbin/visudo", "/usr/bin/visudo"]
                .into_iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
                .ok_or("supported visudo was not found at /usr/sbin/visudo or /usr/bin/visudo")?;
            let visudo = std::fs::canonicalize(visudo)?;
            trusted_visudo(&Metadata::of(&std::fs::metadata(&visudo)?))?;
            Ok(Self::of(provider, visudo, 0, 0))
        }

        /// `provider`'s installation at its fixed paths, owned by `uid`
        /// and `gid`, its policy validated by `visudo`.
        pub(crate) fn of(provider: Provider, visudo: PathBuf, uid: u32, gid: u32) -> Self {
            Self {
                state_root: PathBuf::from("/var/lib/open-radio/fixture").join(provider.as_str()),
                install_lock: PathBuf::from("/var/lib/open-radio/fixture/install.lock"),
                sudoers_main: PathBuf::from("/etc/sudoers"),
                visudo,
                expected_uid: uid,
                expected_gid: gid,
            }
        }

        fn lock_file(&self, mode: u32) -> LockFile {
            LockFile {
                mode,
                uid: self.expected_uid,
                gid: self.expected_gid,
            }
        }

        fn generations(&self) -> PathBuf {
            self.state_root.join("generations")
        }

        fn transactions(&self) -> PathBuf {
            self.state_root.join("transactions")
        }

        fn receipts(&self) -> PathBuf {
            self.state_root.join("receipts")
        }

        fn current(&self) -> PathBuf {
            self.state_root.join("current")
        }

        fn journal(&self) -> PathBuf {
            self.state_root.join("transaction.json")
        }

        fn session_lock(&self) -> PathBuf {
            self.state_root.join("session.lock")
        }

        fn policy(&self, provider: Provider) -> PathBuf {
            PathBuf::from(provider.policy_path())
        }

        fn stable_target(&self, artifact: &Artifact) -> PathBuf {
            artifact.target.clone()
        }
    }

    /// Install the prepared `source` of `provider` in `fs` as `operator`
    /// (user `operator_uid`), the system's other effects through `effects`.
    pub(crate) fn apply<E: Effects>(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        source: &impl Prepared,
        operator: &str,
        operator_uid: u32,
        effects: &mut E,
    ) -> Result<InstallResult> {
        validate_operator(operator)?;
        initialize_layout(fs, layout, provider)?;
        let install_lock = effects
            .lock(&layout.install_lock, layout.lock_file(0o600))?
            .ok_or_else(|| {
                format!(
                    "another fixture installation owns {}",
                    layout.state_root.display()
                )
            })?;
        let session_lock = effects
            .lock(&layout.session_lock(), layout.lock_file(0o644))?
            .ok_or_else(|| format!("provider {provider} is in use by an active HIL session"))?;
        // An error drops both locks, whose destructors unlock them.
        let result = installed(
            fs,
            layout,
            provider,
            source,
            operator,
            operator_uid,
            effects,
        )?;
        Ok(released(result, session_lock, install_lock))
    }

    /// The installation once both locks are held.
    fn installed(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        source: &impl Prepared,
        operator: &str,
        operator_uid: u32,
        effects: &mut impl Effects,
    ) -> Result<InstallResult> {
        effects.require_provider_idle(provider)?;

        recover_if_needed(fs, layout, provider, effects)?;
        let bundle = load_bundle(source, provider, operator, operator_uid)?;
        let transaction = format!("{}-{:08x}", &bundle.generation[..16], std::process::id());
        let existing = classify_existing(fs, layout, provider)?;
        let previous_current = match &existing {
            ExistingInstallation::Versioned(generation) => Some(generation.clone()),
            ExistingInstallation::Fresh => None,
        };
        let previous_generation = previous_current.clone();
        let policy = policy_bytes(&bundle)?;
        let policy_sha256 = oer_tools_os_durable::sha256_bytes(&policy);
        let mut base = InstallResult {
            schema: RECEIPT_SCHEMA,
            provider,
            transaction: transaction.clone(),
            generation: bundle.generation.clone(),
            source: bundle.source.clone(),
            artifacts: bundle.artifacts.clone(),
            runtime_contract: bundle.runtime_contract.clone(),
            policy_sha256,
            previous_generation: previous_generation.clone(),
            checks: vec![
                "imported-artifact-identity".to_owned(),
                "candidate-effective-policy".to_owned(),
                "published-owner-mode".to_owned(),
                "effective-policy".to_owned(),
                "finite-helper-capabilities".to_owned(),
            ],
            state: InstallState::Prepared,
            changed: previous_generation.as_deref() != Some(&bundle.generation),
            activation_committed: false,
            software_verified: false,
            hardware_acceptance_performed: false,
            primary_error: None,
            recovery_error: None,
        };

        if previous_current.as_deref() == Some(&bundle.generation) {
            verify_installation(fs, layout, &bundle, &policy, effects)?;
            base.state = InstallState::SoftwareVerified;
            base.changed = false;
            base.activation_committed = true;
            base.software_verified = true;
            if let Err(error) = write_receipt(fs, layout, &base) {
                base.state = InstallState::RecoveryRequired;
                base.primary_error = Some(error.to_string());
            }
            return Ok(base);
        }

        let transaction_directory = layout.transactions().join(&transaction);
        if fs.metadata(&transaction_directory).is_ok() {
            return Err(format!(
                "unowned transaction directory requires operator recovery: {}",
                transaction_directory.display()
            )
            .into());
        }
        fs.create_dir(&transaction_directory)?;
        set_owner_mode(
            fs,
            &transaction_directory,
            layout.expected_uid,
            layout.expected_gid,
            0o700,
        )?;
        require_secure_directory(fs, layout, &transaction_directory, 0o700)?;

        import_generation(
            fs,
            layout,
            &transaction_directory,
            source,
            &bundle,
            &policy,
            operator_uid,
        )?;
        let stable_backups = backup_stable_targets(fs, layout, &transaction_directory, &bundle)?;
        let policy_backup = backup_file(
            fs,
            layout,
            &layout.policy(provider),
            &transaction_directory,
            "policy",
        )?;
        base.previous_generation = previous_generation.clone();
        let mut journal = Journal {
            schema: JOURNAL_SCHEMA,
            provider,
            transaction: transaction.clone(),
            bundle: bundle.clone(),
            previous_generation,
            previous_current,
            phase: Phase::Imported,
            stable_backups,
            policy_backup,
        };
        write_journal(fs, layout, &journal)?;

        let result = (|| -> Result<()> {
            effects.checkpoint(Stage::Imported)?;
            prepare_stable_entries(fs, layout, &journal)?;
            journal.phase = Phase::LinksPrepared;
            write_journal(fs, layout, &journal)?;
            effects.checkpoint(Stage::LinksPrepared)?;

            let candidate = transaction_directory.join("sudoers.candidate");
            atomic_write(
                fs,
                &candidate,
                &policy,
                0o440,
                layout.expected_uid,
                layout.expected_gid,
            )?;
            require_secure_file(fs, layout, &candidate, 0o440)?;
            effects.validate_candidate(layout, &candidate)?;
            effects.checkpoint(Stage::CandidateValidated)?;
            publish_policy(fs, layout, &journal, &candidate)?;
            effects.validate_effective(layout)?;
            journal.phase = Phase::PolicyPublished;
            write_journal(fs, layout, &journal)?;
            effects.checkpoint(Stage::PolicyPublished)?;

            switch_current(fs, layout, &bundle.generation)?;
            base.activation_committed = true;
            journal.phase = Phase::Activated;
            write_journal(fs, layout, &journal)?;
            effects.checkpoint(Stage::Activated)?;

            verify_installation(fs, layout, &bundle, &policy, effects)?;
            base.software_verified = true;
            effects.checkpoint(Stage::SoftwareVerified)?;
            base.state = InstallState::SoftwareVerified;
            effects.checkpoint(Stage::Receipt)?;
            write_receipt(fs, layout, &base)?;
            clear_journal(fs, layout, &journal)?;
            Ok(())
        })();

        if let Err(error) = result {
            base.primary_error = Some(error.to_string());
            if journal.phase == Phase::Activated && base.state == InstallState::SoftwareVerified {
                base.state = InstallState::RecoveryRequired;
                return Ok(base);
            }
            match rollback(fs, layout, &journal, effects) {
                Ok(()) => {
                    base.state = InstallState::RolledBack;
                    base.activation_committed = false;
                    base.software_verified = false;
                }
                Err(recovery) => {
                    base.state = InstallState::RecoveryRequired;
                    base.recovery_error = Some(recovery.to_string());
                }
            }
        }
        Ok(base)
    }

    /// `result`, once the installation decided it, with its two locks given
    /// back, the session's first. The result stands whatever a release
    /// answers: its failure is reported beside it, on the operator's
    /// standard error, and not in the result, whose errors admission reads
    /// as a failed installation.
    fn released(
        result: InstallResult,
        session_lock: impl Held,
        install_lock: impl Held,
    ) -> InstallResult {
        for released in [session_lock.release(), install_lock.release()] {
            if let Err(error) = released {
                eprintln!(
                    "fixture: the installation of provider {} is done; its lock was not \
                     released: {error}",
                    result.provider.as_str()
                );
            }
        }
        result
    }

    fn initialize_layout(fs: &dyn FileSystem, layout: &Layout, provider: Provider) -> Result<()> {
        for (directory, mode) in [
            (&layout.state_root, 0o755),
            (&layout.generations(), 0o755),
            (&layout.transactions(), 0o700),
            (&layout.receipts(), 0o755),
        ] {
            create_secure_directory(fs, layout, directory, mode)?;
        }
        for spec in provider.artifact_specs() {
            ensure_destination_parent(
                fs,
                layout,
                PathBuf::from(spec.target)
                    .parent()
                    .ok_or("artifact target has no parent")?,
            )?;
        }
        ensure_destination_parent(
            fs,
            layout,
            layout
                .policy(provider)
                .parent()
                .ok_or("policy target has no parent")?,
        )?;
        Ok(())
    }

    fn ensure_destination_parent(
        fs: &dyn FileSystem,
        layout: &Layout,
        directory: &Path,
    ) -> Result<()> {
        if fs.metadata(directory).is_err() {
            ensure_secure_chain(fs, layout, directory, 0o755)?;
        }
        require_existing_secure_parent(fs, layout, directory)
    }

    fn create_secure_directory(
        fs: &dyn FileSystem,
        layout: &Layout,
        directory: &Path,
        mode: u32,
    ) -> Result<()> {
        ensure_secure_chain(fs, layout, directory, mode)?;
        require_secure_directory(fs, layout, directory, mode)
    }

    fn ensure_secure_chain(
        fs: &dyn FileSystem,
        layout: &Layout,
        destination: &Path,
        final_mode: u32,
    ) -> Result<()> {
        let relative = destination
            .strip_prefix("/")
            .map_err(|_| "installation destination escapes its fixed root")?;
        let mut current = PathBuf::from("/");
        for component in relative.components() {
            let Component::Normal(component) = component else {
                return Err("installation destination contains path traversal".into());
            };
            current.push(component);
            match fs.symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata.kind != Kind::Directory
                        || metadata.uid != layout.expected_uid
                        || metadata.gid != layout.expected_gid
                        || metadata.mode & 0o022 != 0
                    {
                        return Err(format!(
                            "installation path component is unsafe: {}",
                            current.display()
                        )
                        .into());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    fs.create_dir(&current)?;
                    let mode = if current == destination {
                        final_mode
                    } else {
                        0o755
                    };
                    set_owner_mode(fs, &current, layout.expected_uid, layout.expected_gid, mode)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn require_secure_directory(
        fs: &dyn FileSystem,
        layout: &Layout,
        path: &Path,
        expected_mode: u32,
    ) -> Result<()> {
        let metadata = fs.symlink_metadata(path)?;
        if metadata.kind != Kind::Directory
            || metadata.uid != layout.expected_uid
            || metadata.gid != layout.expected_gid
            || metadata.mode & 0o777 != expected_mode
            || metadata.mode & 0o022 != 0
        {
            return Err(format!(
                "insecure root-owned installation directory: {}",
                path.display()
            )
            .into());
        }
        Ok(())
    }

    fn require_secure_file(
        fs: &dyn FileSystem,
        layout: &Layout,
        path: &Path,
        expected_mode: u32,
    ) -> Result<()> {
        let metadata = fs.symlink_metadata(path)?;
        if metadata.kind != Kind::File
            || metadata.uid != layout.expected_uid
            || metadata.gid != layout.expected_gid
            || metadata.mode & 0o777 != expected_mode
        {
            return Err(format!(
                "installed file has wrong type, owner or mode: {}",
                path.display()
            )
            .into());
        }
        Ok(())
    }

    /// How [`open_lock`] found its lock file.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum Opened {
        /// This open created it.
        Created,
        /// It was there.
        Existing,
    }

    /// The lock file `path`, opened without following a link and made
    /// with `mode` where it is missing, and whether this open made it: the
    /// thin line of [`RuntimeEffects::lock`], whose answer [`settle_lock`]
    /// decides on.
    fn open_lock(path: &Path, mode: u32) -> Result<(File, Opened)> {
        Ok(
            match OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .mode(mode)
                .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
                .open(path)
            {
                Ok(file) => (file, Opened::Created),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
                        .open(path)?,
                    Opened::Existing,
                ),
                Err(error) => return Err(error.into()),
            },
        )
    }

    /// The lock file `path` once it is open: the mode of a file this open
    /// `Created` set to `lock`'s, which the umask may have narrowed, and
    /// never an existing file's; then the file the open names, as its
    /// `fstat` answers, checked ([`lock_file`]).
    pub(crate) fn settle_lock(
        fs: &dyn FileSystem,
        path: &Path,
        lock: LockFile,
        opened: Opened,
        fstat: impl FnOnce() -> std::io::Result<Metadata>,
    ) -> Result<()> {
        if opened == Opened::Created {
            fs.set_mode(path, lock.mode)?;
        }
        lock_file(&fstat()?, path, lock)
    }

    /// The open lock file `path`, whose file is `metadata`: a regular file
    /// of `lock`'s owner and mode.
    pub(crate) fn lock_file(metadata: &Metadata, path: &Path, lock: LockFile) -> Result<()> {
        if metadata.kind != Kind::File
            || metadata.uid != lock.uid
            || metadata.gid != lock.gid
            || metadata.mode & 0o777 != lock.mode
        {
            return Err(format!(
                "installation lock has unsafe ownership or mode: {}",
                path.display()
            )
            .into());
        }
        Ok(())
    }

    fn load_bundle(
        source: &impl Prepared,
        provider: Provider,
        operator: &str,
        operator_uid: u32,
    ) -> Result<Bundle> {
        let directory = source.open()?;
        let metadata = directory.metadata()?;
        if metadata.uid != operator_uid || metadata.mode & 0o022 != 0 {
            return Err("prepared bundle directory must be owned by the operator and not group/world writable".into());
        }
        let Member {
            metadata: manifest_metadata,
            bytes: mut manifest,
        } = member(&directory, "bundle.json")?;
        if manifest_metadata.len > MAX_MANIFEST_BYTES {
            return Err("prepared bundle manifest is too large".into());
        }
        if manifest_metadata.uid != operator_uid || manifest_metadata.mode & 0o022 != 0 {
            return Err("prepared bundle manifest has unsafe ownership or mode".into());
        }
        let mut bytes = Vec::new();
        manifest.read_to_end(&mut bytes)?;
        let bundle: Bundle = serde_json::from_slice(&bytes)?;
        validate_bundle(&bundle, provider, operator)?;
        Ok(bundle)
    }

    fn validate_bundle(bundle: &Bundle, provider: Provider, operator: &str) -> Result<()> {
        if bundle.schema != BUNDLE_SCHEMA
            || bundle.provider != provider
            || bundle.operator != operator
            || bundle.runtime_contract != provider.runtime_contract()
            || bundle.generation.len() != 64
            || !bundle
                .generation
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || bundle.source.commit.len() != 40
            || !bundle
                .source
                .commit
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || bundle.source.workspace_state_sha256.len() != 64
            || !bundle
                .source
                .workspace_state_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err("prepared bundle identity or provider contract is invalid".into());
        }
        validate_adapters(&bundle.allowed_bluetooth_adapters)?;
        let specs = provider.artifact_specs();
        if bundle.artifacts.len() != specs.len() {
            return Err("prepared bundle artifact set is incomplete".into());
        }
        for (artifact, expected) in bundle.artifacts.iter().zip(specs) {
            if artifact.role != expected.role
                || artifact.file_name != expected.name
                || artifact.target != Path::new(expected.target)
                || artifact.mode != expected.mode
                || artifact.sha256.len() != 64
                || !artifact
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(format!(
                    "unexpected artifact declaration for role {:?}",
                    artifact.role
                )
                .into());
            }
        }
        let mut identity = bundle.clone();
        identity.generation.clear();
        if oer_tools_os_durable::sha256_bytes(&serde_json::to_vec(&identity)?) != bundle.generation
        {
            return Err("prepared bundle generation does not match its manifest".into());
        }
        Ok(())
    }

    fn import_generation(
        fs: &dyn FileSystem,
        layout: &Layout,
        transaction: &Path,
        source: &impl Prepared,
        bundle: &Bundle,
        policy: &[u8],
        operator_uid: u32,
    ) -> Result<PathBuf> {
        let final_path = layout.generations().join(&bundle.generation);
        if fs.metadata(&final_path).is_ok() {
            verify_generation(fs, layout, &final_path, &bundle.artifacts)?;
            require_secure_file(fs, layout, &final_path.join("sudoers.policy"), 0o440)?;
            if fs.read(&final_path.join("sudoers.policy"))? != policy {
                return Err("installed generation policy identity mismatch".into());
            }
            return Ok(final_path);
        }
        let staging = transaction.join("generation");
        fs.create_dir(&staging)?;
        set_owner_mode(
            fs,
            &staging,
            layout.expected_uid,
            layout.expected_gid,
            0o700,
        )?;
        let artifacts_directory = source.open()?.directory("artifacts")?;
        let artifacts_metadata = artifacts_directory.metadata()?;
        if artifacts_metadata.uid != operator_uid || artifacts_metadata.mode & 0o022 != 0 {
            return Err("prepared artifact directory has unsafe ownership or mode".into());
        }
        for artifact in &bundle.artifacts {
            let Member {
                metadata,
                bytes: mut source,
            } = member(&artifacts_directory, &artifact.file_name)?;
            if metadata.kind != Kind::File
                || metadata.uid != operator_uid
                || metadata.mode & 0o022 != 0
            {
                return Err(
                    format!("bundle artifact is not regular: {}", artifact.file_name).into(),
                );
            }
            let destination = staging.join(&artifact.file_name);
            let mut target = fs.create_new(&destination, 0o600)?;
            let mut digest = Sha256::new();
            let mut size = 0_u64;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let count = source.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                target.write_all(&buffer[..count])?;
                digest.update(&buffer[..count]);
                size += count as u64;
            }
            target.sync_all()?;
            if size != artifact.size_bytes || format!("{:x}", digest.finalize()) != artifact.sha256
            {
                return Err(format!(
                    "bundle artifact changed after preparation: {}",
                    artifact.file_name
                )
                .into());
            }
            set_owner_mode(
                fs,
                &destination,
                layout.expected_uid,
                layout.expected_gid,
                artifact.mode,
            )?;
        }
        atomic_write(
            fs,
            &staging.join("sudoers.policy"),
            policy,
            0o440,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        fs.rename(&staging, &final_path)?;
        fs.set_mode(&final_path, 0o555)?;
        sync_parent(fs, &final_path)?;
        verify_generation(fs, layout, &final_path, &bundle.artifacts)?;
        require_secure_file(fs, layout, &final_path.join("sudoers.policy"), 0o440)?;
        Ok(final_path)
    }

    fn verify_generation(
        fs: &dyn FileSystem,
        layout: &Layout,
        generation: &Path,
        artifacts: &[Artifact],
    ) -> Result<()> {
        require_secure_directory(fs, layout, generation, 0o555)?;
        for artifact in artifacts {
            let path = generation.join(&artifact.file_name);
            require_secure_file(fs, layout, &path, artifact.mode)?;
            let bytes = fs.read(&path)?;
            if bytes.len() as u64 != artifact.size_bytes
                || oer_tools_os_durable::sha256_bytes(&bytes) != artifact.sha256
            {
                return Err(
                    format!("installed artifact identity mismatch: {}", path.display()).into(),
                );
            }
        }
        Ok(())
    }

    /// Classify the receipt-selected artifacts without accessing sudoers. Its
    /// directory may be unsearchable by the operator (normally mode 0750).
    pub(crate) fn inspect_existing(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
    ) -> Result<ExistingInstallation> {
        for directory in [&layout.state_root, &layout.generations()] {
            match fs.symlink_metadata(directory) {
                Ok(_) => {
                    require_existing_secure_parent(fs, layout, directory)?;
                    require_secure_directory(fs, layout, directory, 0o755)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        match fs.symlink_metadata(&layout.journal()) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err("unfinished fixture transaction requires installer recovery".into());
            }
        }
        let current = read_current(fs, layout)?;
        let receipt = current
            .as_deref()
            .map(|generation| installed_receipt(fs, layout, provider, generation))
            .transpose()?;
        let specs = provider.artifact_specs();
        for spec in specs {
            let target = PathBuf::from(spec.target);
            let parent = target.parent().ok_or("stable target has no parent")?;
            match fs.symlink_metadata(parent) {
                Ok(_) => require_existing_secure_parent(fs, layout, parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let installed = receipt.as_ref().and_then(|receipt| {
                receipt
                    .artifacts
                    .iter()
                    .find(|artifact| artifact.role == spec.role)
            });
            let metadata = match fs.symlink_metadata(&target) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if installed.is_some() {
                        return Err(format!(
                            "partial or inconsistent fixture installation: installed artifact is missing: {}",
                            target.display()
                        ).into());
                    }
                    continue;
                }
                Err(error) => return Err(error.into()),
                Ok(metadata) => metadata,
            };
            let Some(installed) = installed else {
                return Err(format!(
                    "unmanaged fixture file requires explicit recovery: {}",
                    target.display()
                )
                .into());
            };
            if spec.role.is_launcher() {
                require_secure_file(fs, layout, &target, spec.mode)?;
                if oer_tools_os_durable::sha256_bytes(&fs.read(&target)?) != installed.sha256 {
                    return Err(format!(
                        "installed launcher identity mismatch: {}",
                        target.display()
                    )
                    .into());
                }
            } else if metadata.kind != Kind::Link
                || fs.read_link(&target)? != layout.current().join(spec.name)
            {
                return Err(format!(
                    "fixture stable path does not select the installed generation: {}",
                    target.display()
                )
                .into());
            }
        }
        Ok(match current {
            Some(generation) => ExistingInstallation::Versioned(generation),
            None => ExistingInstallation::Fresh,
        })
    }

    fn classify_existing(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
    ) -> Result<ExistingInstallation> {
        let existing = inspect_existing(fs, layout, provider)?;
        let policy = layout.policy(provider);
        require_existing_secure_parent(
            fs,
            layout,
            policy.parent().ok_or("policy target has no parent")?,
        )?;
        let policy_exists = match fs.symlink_metadata(&policy) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
            Ok(metadata) if metadata.kind == Kind::File => {
                require_secure_file(fs, layout, &layout.policy(provider), 0o440)?;
                true
            }
            Ok(_) => return Err("fixture sudoers policy is not a regular file".into()),
        };
        match (&existing, policy_exists) {
            (ExistingInstallation::Versioned(_), true) | (ExistingInstallation::Fresh, false) => {
                Ok(existing)
            }
            _ => {
                Err("partial or inconsistent fixture installation requires manual recovery".into())
            }
        }
    }

    fn installed_receipt(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        generation: &str,
    ) -> Result<InstallResult> {
        let path = layout.state_root.join("receipt.json");
        require_secure_file(fs, layout, &path, 0o444)?;
        if fs.metadata(&path)?.len > MAX_MANIFEST_BYTES {
            return Err("installed fixture receipt is too large".into());
        }
        let receipt: InstallResult = serde_json::from_slice(&fs.read(&path)?)?;
        if receipt.schema != RECEIPT_SCHEMA
            || receipt.provider != provider
            || receipt.generation != generation
            || receipt.state != InstallState::SoftwareVerified
            || !receipt.activation_committed
            || !receipt.software_verified
            || receipt.primary_error.is_some()
            || receipt.recovery_error.is_some()
            || receipt.artifacts.is_empty()
        {
            return Err(
                "installed receipt does not prove the selected committed generation".into(),
            );
        }
        for (index, artifact) in receipt.artifacts.iter().enumerate() {
            let spec = provider
                .artifact_specs()
                .iter()
                .find(|spec| spec.role == artifact.role)
                .ok_or("installed receipt has an unknown artifact role")?;
            if artifact.file_name != spec.name
                || artifact.target != Path::new(spec.target)
                || artifact.mode != spec.mode
                || artifact.sha256.len() != 64
                || !artifact
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                || receipt
                    .artifacts
                    .iter()
                    .take(index)
                    .any(|previous| previous.role == artifact.role)
            {
                return Err("installed receipt has an invalid artifact declaration".into());
            }
        }
        verify_generation(
            fs,
            layout,
            &layout.generations().join(generation),
            &receipt.artifacts,
        )?;
        Ok(receipt)
    }

    fn backup_stable_targets(
        fs: &dyn FileSystem,
        layout: &Layout,
        transaction: &Path,
        bundle: &Bundle,
    ) -> Result<Vec<FileBackup>> {
        let mut states = Vec::new();
        for (index, artifact) in bundle.artifacts.iter().enumerate() {
            states.push(backup_file(
                fs,
                layout,
                &layout.stable_target(artifact),
                transaction,
                &format!("stable-{index}"),
            )?);
        }
        Ok(states)
    }

    fn backup_file(
        fs: &dyn FileSystem,
        layout: &Layout,
        source: &Path,
        transaction: &Path,
        name: &str,
    ) -> Result<FileBackup> {
        let metadata = match fs.symlink_metadata(source) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(FileBackup::Absent);
            }
            Err(error) => return Err(error.into()),
        };
        if metadata.kind == Kind::Link {
            return Ok(FileBackup::Symlink {
                target: fs.read_link(source)?,
            });
        }
        if metadata.kind != Kind::File
            || metadata.uid != layout.expected_uid
            || metadata.gid != layout.expected_gid
            || metadata.mode & 0o022 != 0
        {
            return Err(
                format!("existing installation file is unsafe: {}", source.display()).into(),
            );
        }
        let backup = transaction.join(name);
        fs.copy(source, &backup)?;
        let mode = metadata.mode & 0o777;
        set_owner_mode(fs, &backup, layout.expected_uid, layout.expected_gid, mode)?;
        Ok(FileBackup::Regular {
            name: name.to_owned(),
            mode,
        })
    }

    fn prepare_stable_entries(
        fs: &dyn FileSystem,
        layout: &Layout,
        journal: &Journal,
    ) -> Result<()> {
        for artifact in &journal.bundle.artifacts {
            let target = layout.stable_target(artifact);
            let parent = target.parent().ok_or("stable target has no parent")?;
            require_existing_secure_parent(fs, layout, parent)?;
            if artifact.role.is_launcher() {
                let bytes = fs.read(
                    &layout
                        .generations()
                        .join(&journal.bundle.generation)
                        .join(&artifact.file_name),
                )?;
                let temporary = parent.join(format!(
                    ".open-radio-launcher-{}.{}",
                    journal.provider, journal.transaction
                ));
                atomic_write(
                    fs,
                    &temporary,
                    &bytes,
                    artifact.mode,
                    layout.expected_uid,
                    layout.expected_gid,
                )?;
                fs.rename(&temporary, &target)?;
                sync_parent(fs, &target)?;
            } else {
                let link_target = layout.current().join(&artifact.file_name);
                atomic_symlink(fs, &link_target, &target, &journal.transaction)?;
            }
        }
        Ok(())
    }

    fn publish_policy(
        fs: &dyn FileSystem,
        layout: &Layout,
        journal: &Journal,
        candidate: &Path,
    ) -> Result<()> {
        let policy = layout.policy(journal.provider);
        let parent = policy.parent().ok_or("policy path has no parent")?;
        require_existing_secure_parent(fs, layout, parent)?;
        let temporary = parent.join(format!(
            ".open-radio-{}.{}",
            journal.provider, journal.transaction
        ));
        let bytes = fs.read(candidate)?;
        atomic_write(
            fs,
            &temporary,
            &bytes,
            0o440,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        require_secure_file(fs, layout, &temporary, 0o440)?;
        fs.rename(&temporary, &policy)?;
        sync_parent(fs, &policy)
    }

    fn switch_current(fs: &dyn FileSystem, layout: &Layout, generation: &str) -> Result<()> {
        let target = PathBuf::from("generations").join(generation);
        atomic_symlink(fs, &target, &layout.current(), generation)
    }

    fn verify_installation(
        fs: &dyn FileSystem,
        layout: &Layout,
        bundle: &Bundle,
        policy: &[u8],
        effects: &mut impl Effects,
    ) -> Result<()> {
        let current = read_current(fs, layout)?;
        if current.as_deref() != Some(bundle.generation.as_str()) {
            return Err("active generation changed during verification".into());
        }
        let generation = layout.generations().join(&bundle.generation);
        verify_generation(fs, layout, &generation, &bundle.artifacts)?;
        for artifact in &bundle.artifacts {
            let target = layout.stable_target(artifact);
            let metadata = fs.symlink_metadata(&target)?;
            if artifact.role.is_launcher() {
                if metadata.kind != Kind::File
                    || metadata.uid != layout.expected_uid
                    || metadata.gid != layout.expected_gid
                    || metadata.mode & 0o777 != artifact.mode
                    || oer_tools_os_durable::sha256_bytes(&fs.read(&target)?) != artifact.sha256
                {
                    return Err(format!(
                        "stable fixture launcher differs from the committed artifact: {}",
                        target.display()
                    )
                    .into());
                }
            } else if metadata.kind != Kind::Link
                || fs.read_link(&target)? != layout.current().join(&artifact.file_name)
            {
                return Err(format!(
                    "stable fixture path does not select current generation: {}",
                    target.display()
                )
                .into());
            }
        }
        let active_policy = layout.policy(bundle.provider);
        require_secure_file(fs, layout, &active_policy, 0o440)?;
        if fs.read(&active_policy)? != policy {
            return Err("active fixture policy differs from the validated candidate".into());
        }
        effects.validate_effective(layout)?;
        let helper_name = match bundle.provider {
            Provider::LinuxNet => "open-radio-net",
        };
        effects.verify_capabilities(&generation.join(helper_name), &bundle.runtime_contract)
    }

    fn recover_if_needed(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        effects: &mut impl Effects,
    ) -> Result<()> {
        let journal_path = layout.journal();
        match fs.symlink_metadata(&journal_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
            Ok(_) => require_secure_file(fs, layout, &journal_path, 0o600)?,
        }
        let bytes = fs.read(&journal_path)?;
        let journal: Journal = serde_json::from_slice(&bytes)?;
        if journal.schema != JOURNAL_SCHEMA || journal.provider != provider {
            return Err("unsupported persisted fixture transaction journal".into());
        }
        if journal.phase == Phase::Activated {
            let policy = policy_bytes(&journal.bundle)?;
            match verify_installation(fs, layout, &journal.bundle, &policy, effects) {
                Ok(()) => {
                    let result =
                        result_from_journal(&journal, InstallState::SoftwareVerified, None, None);
                    write_receipt(fs, layout, &result)?;
                    clear_journal(fs, layout, &journal)?;
                    return Ok(());
                }
                Err(primary) => {
                    rollback(fs, layout, &journal, effects).map_err(|recovery| -> Box<dyn std::error::Error + Send + Sync> {
                        format!("interrupted activated transaction failed verification ({primary}) and rollback ({recovery})").into()
                    })?;
                    return Ok(());
                }
            }
        }
        rollback(fs, layout, &journal, effects)
    }

    fn rollback(
        fs: &dyn FileSystem,
        layout: &Layout,
        journal: &Journal,
        effects: &mut impl Effects,
    ) -> Result<()> {
        effects.checkpoint(Stage::Rollback)?;
        if let Some(previous) = &journal.previous_current {
            switch_current(fs, layout, previous)?;
        } else if fs.symlink_metadata(&layout.current()).is_ok() {
            fs.remove_file(&layout.current())?;
            sync_parent(fs, &layout.current())?;
        }
        let transaction = layout.transactions().join(&journal.transaction);
        for (index, (artifact, backup)) in journal
            .bundle
            .artifacts
            .iter()
            .zip(&journal.stable_backups)
            .enumerate()
        {
            restore_backup(
                fs,
                layout,
                &layout.stable_target(artifact),
                &transaction,
                backup,
                &format!("restore-{index}"),
            )?;
        }
        restore_backup(
            fs,
            layout,
            &layout.policy(journal.provider),
            &transaction,
            &journal.policy_backup,
            "restore-policy",
        )?;
        effects.validate_effective(layout)?;
        clear_journal(fs, layout, journal)
    }

    fn restore_backup(
        fs: &dyn FileSystem,
        layout: &Layout,
        target: &Path,
        transaction: &Path,
        backup: &FileBackup,
        temporary_name: &str,
    ) -> Result<()> {
        let parent = target.parent().ok_or("restore target has no parent")?;
        let temporary = parent.join(format!(".{temporary_name}"));
        let _ = fs.remove_file(&temporary);
        match backup {
            FileBackup::Absent => {
                if fs.symlink_metadata(target).is_ok() {
                    fs.remove_file(target)?;
                }
            }
            FileBackup::Symlink { target: link } => {
                fs.create_symlink(link, &temporary)?;
                fs.rename(&temporary, target)?;
            }
            FileBackup::Regular { name, mode } => {
                fs.copy(&transaction.join(name), &temporary)?;
                set_owner_mode(
                    fs,
                    &temporary,
                    layout.expected_uid,
                    layout.expected_gid,
                    *mode,
                )?;
                fs.rename(&temporary, target)?;
            }
        }
        sync_parent(fs, target)
    }

    fn read_current(fs: &dyn FileSystem, layout: &Layout) -> Result<Option<String>> {
        let metadata = match fs.symlink_metadata(&layout.current()) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.kind != Kind::Link {
            return Err("active fixture generation selector is not a symlink".into());
        }
        let target = fs.read_link(&layout.current())?;
        let mut components = target.components();
        if components.next() != Some(Component::Normal("generations".as_ref())) {
            return Err("active fixture generation selector has an unexpected target".into());
        }
        let Some(Component::Normal(generation)) = components.next() else {
            return Err("active fixture generation selector has no generation".into());
        };
        if components.next().is_some() {
            return Err("active fixture generation selector traverses outside generations".into());
        }
        let generation = generation
            .to_str()
            .ok_or("active generation is not UTF-8")?
            .to_owned();
        require_secure_directory(fs, layout, &layout.generations().join(&generation), 0o555)?;
        Ok(Some(generation))
    }

    /// Every operation of the laptop network helper the operator runs
    /// without a password: each `case` of `hil/host/linux-net/open-radio-net`.
    pub(crate) const LINUX_NET_OPERATIONS: [&str; 16] = [
        "ap",
        "capabilities",
        "identity",
        "client",
        "client-dhcp",
        "client-aqm",
        "observer",
        "monitor",
        "monitor-1",
        "monitor-6",
        "monitor-11",
        "managed",
        "stop",
        "status",
        "usb-reset",
        "kernel-log",
    ];

    pub(crate) fn policy_bytes(bundle: &Bundle) -> Result<Vec<u8>> {
        let operator = &bundle.operator;
        validate_operator(operator)?;
        let mut lines = Vec::new();
        match bundle.provider {
            Provider::LinuxNet => {
                lines.push(format!(
                    "{operator} ALL=(root) NOPASSWD: /usr/local/libexec/open-radio-probe \"\""
                ));
                for operation in LINUX_NET_OPERATIONS {
                    lines.push(format!(
                        "{operator} ALL=(root) NOPASSWD: /usr/local/sbin/open-radio-net {operation}"
                    ));
                }
            }
        }
        Ok(format!("{}\n", lines.join("\n")).into_bytes())
    }

    fn write_journal(fs: &dyn FileSystem, layout: &Layout, journal: &Journal) -> Result<()> {
        atomic_json(
            fs,
            &layout.journal(),
            journal,
            0o600,
            layout.expected_uid,
            layout.expected_gid,
        )
    }

    fn write_receipt(fs: &dyn FileSystem, layout: &Layout, result: &InstallResult) -> Result<()> {
        atomic_json(
            fs,
            &layout
                .receipts()
                .join(format!("{}.json", result.generation)),
            result,
            0o444,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        atomic_json(
            fs,
            &layout.state_root.join("receipt.json"),
            result,
            0o444,
            layout.expected_uid,
            layout.expected_gid,
        )
    }

    fn clear_journal(fs: &dyn FileSystem, layout: &Layout, journal: &Journal) -> Result<()> {
        match fs.symlink_metadata(&layout.journal()) {
            Ok(_) => {
                fs.remove_file(&layout.journal())?;
                sync_parent(fs, &layout.journal())?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let transaction = layout.transactions().join(&journal.transaction);
        if fs.metadata(&transaction).is_ok() {
            fs.remove_dir_all(&transaction)?;
        }
        Ok(())
    }

    fn result_from_journal(
        journal: &Journal,
        state: InstallState,
        primary_error: Option<String>,
        recovery_error: Option<String>,
    ) -> InstallResult {
        let policy_sha256 = policy_bytes(&journal.bundle)
            .map(|bytes| oer_tools_os_durable::sha256_bytes(&bytes))
            .unwrap_or_default();
        InstallResult {
            schema: RECEIPT_SCHEMA,
            provider: journal.provider,
            transaction: journal.transaction.clone(),
            generation: journal.bundle.generation.clone(),
            source: journal.bundle.source.clone(),
            artifacts: journal.bundle.artifacts.clone(),
            runtime_contract: journal.bundle.runtime_contract.clone(),
            policy_sha256,
            previous_generation: journal.previous_generation.clone(),
            checks: vec![
                "imported-artifact-identity".to_owned(),
                "candidate-effective-policy".to_owned(),
                "published-owner-mode".to_owned(),
                "effective-policy".to_owned(),
                "finite-helper-capabilities".to_owned(),
            ],
            state,
            changed: true,
            activation_committed: true,
            software_verified: state == InstallState::SoftwareVerified,
            hardware_acceptance_performed: false,
            primary_error,
            recovery_error,
        }
    }

    fn atomic_json(
        fs: &dyn FileSystem,
        path: &Path,
        value: &impl Serialize,
        mode: u32,
        uid: u32,
        gid: u32,
    ) -> Result<()> {
        let mut bytes = serde_json::to_vec_pretty(value)?;
        bytes.push(b'\n');
        atomic_write(fs, path, &bytes, mode, uid, gid)
    }

    fn atomic_write(
        fs: &dyn FileSystem,
        path: &Path,
        bytes: &[u8],
        mode: u32,
        uid: u32,
        gid: u32,
    ) -> Result<()> {
        let parent = path.parent().ok_or("atomic output has no parent")?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("output name is not UTF-8")?;
        let temporary = parent.join(format!(".{name}.new"));
        let _ = fs.remove_file(&temporary);
        let mut file = fs.create_new(&temporary, mode)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        set_owner_mode(fs, &temporary, uid, gid, mode)?;
        fs.rename(&temporary, path)?;
        sync_parent(fs, path)
    }

    fn atomic_symlink(
        fs: &dyn FileSystem,
        target: &Path,
        path: &Path,
        identity: &str,
    ) -> Result<()> {
        let parent = path.parent().ok_or("symlink path has no parent")?;
        let temporary = parent.join(format!(
            ".open-radio-{}",
            &identity[..identity.len().min(24)]
        ));
        let _ = fs.remove_file(&temporary);
        fs.create_symlink(target, &temporary)?;
        fs.rename(&temporary, path)?;
        sync_parent(fs, path)
    }

    fn sync_parent(fs: &dyn FileSystem, path: &Path) -> Result<()> {
        fs.sync_directory(path.parent().ok_or("path has no parent")?)?;
        Ok(())
    }

    fn set_owner_mode(
        fs: &dyn FileSystem,
        path: &Path,
        uid: u32,
        gid: u32,
        mode: u32,
    ) -> Result<()> {
        fs.set_owner(path, uid, gid)?;
        fs.set_mode(path, mode)?;
        Ok(())
    }

    fn require_existing_secure_parent(
        fs: &dyn FileSystem,
        layout: &Layout,
        path: &Path,
    ) -> Result<()> {
        reject_symlink_components(fs, path)?;
        let metadata = fs.metadata(path)?;
        if metadata.kind != Kind::Directory
            || metadata.uid != layout.expected_uid
            || metadata.gid != layout.expected_gid
            || metadata.mode & 0o022 != 0
        {
            return Err(format!(
                "destination parent is not securely owned: {}",
                path.display()
            )
            .into());
        }
        Ok(())
    }

    fn reject_symlink_components(fs: &dyn FileSystem, path: &Path) -> Result<()> {
        let mut current = PathBuf::new();
        for component in path.components() {
            current.push(component);
            if matches!(component, Component::RootDir) {
                continue;
            }
            if fs.symlink_metadata(&current)?.kind == Kind::Link {
                return Err(format!(
                    "installation path contains a symlink: {}",
                    current.display()
                )
                .into());
            }
        }
        Ok(())
    }

    fn open_absolute_directory(path: &Path) -> Result<File> {
        if !path.is_absolute() {
            return Err("bundle directory must be absolute".into());
        }
        let mut descriptor = open_root()?;
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => {
                    descriptor = openat_directory(
                        &descriptor,
                        name.to_str().ok_or("bundle path is not UTF-8")?,
                    )?;
                }
                _ => return Err("bundle path traversal is not allowed".into()),
            }
        }
        Ok(descriptor)
    }

    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);

    fn open_root() -> Result<File> {
        Ok(rustix::fs::open("/", DIRECTORY, Mode::empty())?.into())
    }

    fn openat_directory(parent: impl AsFd, name: &str) -> Result<File> {
        openat(parent, name, DIRECTORY)
    }

    fn openat(parent: impl AsFd, name: &str, flags: OFlags) -> Result<File> {
        Ok(rustix::fs::openat(parent, name, flags, Mode::empty())?.into())
    }

    /// The operator's user identifier, once `/usr/bin/id` (started under
    /// `parent`) and `sudo`'s variables name the same non-root user.
    fn verify_operator(parent: oer_tools_os_process::Parent, operator: &str) -> Result<u32> {
        validate_operator(operator)?;
        if !rustix::process::geteuid().is_root() {
            return Err("privileged fixture apply must run as root through sudo".into());
        }
        let sudo_uid: u32 = std::env::var("SUDO_UID")
            .map_err(|_| "SUDO_UID is required")?
            .parse()
            .map_err(|_| "SUDO_UID is invalid")?;
        if sudo_uid == 0 {
            return Err("SUDO_UID must identify a non-root operator".into());
        }
        let mut command = oer_tools_os_process::Program::new("/usr/bin/id");
        command.args(["-u", operator]);
        let output =
            oer_tools_os_process::output(parent, &mut command, std::time::Duration::from_secs(5))?;
        if !output.status.success()
            || String::from_utf8(output.stdout)?.trim() != sudo_uid.to_string()
        {
            return Err("SUDO_USER and SUDO_UID do not identify the same operator".into());
        }
        Ok(sudo_uid)
    }

    pub(super) fn system_apply(
        parent: oer_tools_os_process::Parent,
        provider: Provider,
        bundle: &Path,
        operator: &str,
    ) -> Result<InstallResult> {
        let operator_uid = verify_operator(parent, operator)?;
        let layout = Layout::system(provider)?;
        apply(
            &Host,
            &layout,
            provider,
            &HostBundle { path: bundle },
            operator,
            operator_uid,
            &mut RuntimeEffects { parent },
        )
    }

    pub(super) fn system_inspect(provider: Provider) -> Result<ExistingInstallation> {
        inspect_existing(&Host, &Layout::system(provider)?, provider)
    }
}

/// Unprivileged, read-only artifact classification. Apply repeats it under its
/// locks and additionally requires the matching root-owned sudoers policy.
pub fn inspect_system(provider: Provider) -> Result<ExistingInstallation> {
    #[cfg(target_os = "linux")]
    {
        linux::system_inspect(provider)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = provider;
        Err("fixture installation requires Linux".into())
    }
}

#[cfg(target_os = "linux")]
/// Apply `bundle` as root; `visudo` and the helpers start under `parent`.
pub fn apply_system(
    parent: oer_tools_os_process::Parent,
    provider: Provider,
    bundle: &Path,
    operator: &str,
) -> Result<InstallResult> {
    linux::system_apply(parent, provider, bundle, operator)
}

#[cfg(not(target_os = "linux"))]
pub fn apply_system(
    _parent: oer_tools_os_process::Parent,
    _provider: Provider,
    _bundle: &Path,
    _operator: &str,
) -> Result<InstallResult> {
    Err("fixture installation requires Linux".into())
}
