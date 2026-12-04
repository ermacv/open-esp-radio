use std::path::Path;

use super::{InstallResult, Provider};
use crate::Result;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExistingInstallation {
    Fresh,
    Versioned(String),
}

// Installation imports an immutable, root-owned generation; publishing
// `current` is the commit point. Stable operational entry points trampoline
// through fixed launchers, which select `current` only after shared
// admission; auxiliary stable paths still resolve through it. Files are
// written plainly. An error within a run restores the previous entries and
// policy before the commit; after it the run verifies the new generation or
// rolls back. A run cut after its commit leaves `current` on its generation,
// perhaps without its receipt: any next apply verifies what is installed and
// writes the receipt again from the generation's own manifest, or backs the
// generation out when it does not verify. A run cut
// before its commit leaves stable entries or a policy the installer cannot
// prove it wrote: admission and the next apply refuse them, naming each,
// until a person removes or restores them. A generation `current` does not
// name is written again, and a cut run's transaction directory and
// temporaries are removed; the previous generation is not removed.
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
    use serde::Serialize;
    use sha2::{Digest as _, Sha256};

    use super::{ExistingInstallation, InstallResult, Provider, Result};
    use crate::{
        Artifact, BUNDLE_SCHEMA, Bundle, InstallState, RECEIPT_SCHEMA,
        model::validate_adapters,
        prepare::{Helper, require_capabilities, validate_operator},
    };

    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
    /// The prefix of every temporary the installer makes beside a path it
    /// renames over; the next run removes those a cut run left.
    const TEMPORARY: &str = ".open-radio-";

    /// One run's installation, as its rollback reads it: what it installs
    /// and what it replaced.
    #[derive(Debug)]
    struct Transaction {
        provider: Provider,
        transaction: String,
        bundle: Bundle,
        previous_current: Option<String>,
        stable_backups: Vec<FileBackup>,
        policy_backup: FileBackup,
    }

    #[derive(Debug)]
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
        /// The trusted `visudo` that validates the policy.
        visudo: PathBuf,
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
            write_file(
                &Host,
                &composite,
                policy.as_bytes(),
                0o400,
                layout.expected_uid,
                layout.expected_gid,
            )?;
            let result = run_visudo(self.parent, &self.visudo, &["-c", "-f"], Some(&composite));
            let _ = Host.remove_file(&composite);
            result
        }

        fn validate_effective(&mut self, _layout: &Layout) -> Result<()> {
            run_visudo(self.parent, &self.visudo, &["-c"], None)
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
        visudo: &Path,
        args: &[&str],
        file: Option<&Path>,
    ) -> Result<()> {
        let mut command = oer_tools_os_process::Program::new(visudo);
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

    /// The host's trusted `visudo`, which only the apply's effects run.
    fn system_visudo() -> Result<PathBuf> {
        let visudo = ["/usr/sbin/visudo", "/usr/bin/visudo"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .ok_or("supported visudo was not found at /usr/sbin/visudo or /usr/bin/visudo")?;
        let visudo = std::fs::canonicalize(visudo)?;
        trusted_visudo(&Metadata::of(&std::fs::metadata(&visudo)?))?;
        Ok(visudo)
    }

    /// The installation's paths and the owner of its files: what the
    /// inspection, the apply and admission read. The `visudo` that
    /// validates the policy is the apply's effects', not the layout's.
    #[derive(Clone, Debug)]
    pub(crate) struct Layout {
        state_root: PathBuf,
        install_lock: PathBuf,
        sudoers_main: PathBuf,
        expected_uid: u32,
        expected_gid: u32,
    }

    impl Layout {
        /// `provider`'s installation at its fixed paths, owned by `uid`
        /// and `gid`.
        pub(crate) fn of(provider: Provider, uid: u32, gid: u32) -> Self {
            Self {
                state_root: PathBuf::from("/var/lib/open-radio/fixture").join(provider.as_str()),
                install_lock: PathBuf::from("/var/lib/open-radio/fixture/install.lock"),
                sudoers_main: PathBuf::from("/etc/sudoers"),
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

        let bundle = load_bundle(source, provider, operator, operator_uid)?;
        let transaction = format!("{}-{:08x}", &bundle.generation[..16], std::process::id());
        remove_leftovers(fs, layout, provider)?;
        let policy = policy_bytes(&bundle)?;
        let current = read_current(fs, layout)?;
        // The installation a run cut past its commit left, once its
        // generation failed to verify and was backed out.
        let mut backed_out = None;
        if let Some(generation) = &current {
            let same = *generation == bundle.generation;
            if receipt_names(fs, layout, generation)? {
                if same {
                    // The installed bundle again: what is installed is
                    // proven, verifies, and its receipt is written.
                    classify_existing(fs, layout, provider)?;
                    verify_installation(fs, layout, &bundle, &policy, effects)?;
                    return Ok(receipt_written(
                        fs,
                        layout,
                        installed_again(&bundle, &policy, &transaction),
                    ));
                }
            } else {
                // A run cut after its commit left `current` on its
                // generation without its receipt. What is installed is
                // verified as that generation, by the selected bundle or the
                // generation's own manifest, and its receipt written again;
                // a generation that does not verify is backed out.
                let manifest = if same {
                    Ok(bundle.clone())
                } else {
                    generation_manifest(fs, layout, provider, generation)
                };
                let checked = match &manifest {
                    Ok(installed) => policy_bytes(installed).and_then(|installed_policy| {
                        verify_installation(fs, layout, installed, &installed_policy, effects)
                    }),
                    Err(error) => Err(format!("its manifest cannot be read: {error}").into()),
                };
                match (checked, manifest) {
                    (Ok(()), Ok(installed)) => {
                        let receipt =
                            installed_again(&installed, &policy_bytes(&installed)?, &transaction);
                        if same {
                            return Ok(receipt_written(fs, layout, receipt));
                        }
                        write_receipt(fs, layout, &receipt)?;
                    }
                    (Err(failed), manifest) => {
                        backed_out = Some(back_out(
                            fs,
                            layout,
                            provider,
                            generation,
                            manifest.ok().as_ref(),
                            &*failed,
                            effects,
                        )?);
                    }
                    (Ok(()), Err(error)) => return Err(error),
                }
            }
        }
        let existing = match backed_out {
            Some(existing) => existing,
            None => classify_existing(fs, layout, provider)?,
        };
        let previous_current = match &existing {
            ExistingInstallation::Versioned(generation) => Some(generation.clone()),
            ExistingInstallation::Fresh => None,
        };
        let mut base = receipt_of(&bundle, &policy, &transaction, previous_current.clone());

        let transaction_directory = layout.transactions().join(&transaction);
        fs.create_dir(&transaction_directory)?;
        set_owner_mode(
            fs,
            &transaction_directory,
            layout.expected_uid,
            layout.expected_gid,
            0o700,
        )?;
        require_secure_directory(fs, layout, &transaction_directory, 0o700)?;

        import_generation(fs, layout, source, &bundle, &policy, operator_uid)?;
        let stable_backups = backup_stable_targets(fs, layout, &transaction_directory, &bundle)?;
        let policy_backup = backup_file(
            fs,
            layout,
            &layout.policy(provider),
            &transaction_directory,
            "policy",
        )?;
        let plan = Transaction {
            provider,
            transaction: transaction.clone(),
            bundle: bundle.clone(),
            previous_current,
            stable_backups,
            policy_backup,
        };

        let result = (|| -> Result<()> {
            effects.checkpoint(Stage::Imported)?;
            prepare_stable_entries(fs, layout, &plan)?;
            effects.checkpoint(Stage::LinksPrepared)?;

            let candidate = transaction_directory.join("sudoers.candidate");
            write_file(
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
            publish_policy(fs, layout, &plan, &candidate)?;
            effects.validate_effective(layout)?;
            effects.checkpoint(Stage::PolicyPublished)?;

            switch_current(fs, layout, &bundle.generation)?;
            base.activation_committed = true;
            effects.checkpoint(Stage::Activated)?;

            verify_installation(fs, layout, &bundle, &policy, effects)?;
            base.software_verified = true;
            effects.checkpoint(Stage::SoftwareVerified)?;
            base.state = InstallState::SoftwareVerified;
            effects.checkpoint(Stage::Receipt)?;
            write_receipt(fs, layout, &base)?;
            remove_transaction(fs, layout, &plan)?;
            Ok(())
        })();

        if let Err(error) = result {
            base.primary_error = Some(error.to_string());
            // Verified after its commit: applying the same bundle again
            // writes what is missing.
            if base.state == InstallState::SoftwareVerified {
                base.state = InstallState::RecoveryRequired;
                return Ok(base);
            }
            match rollback(fs, layout, &plan, effects) {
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

    /// The receipt of installing `bundle`, whose policy is `policy`, in
    /// the run `transaction`, after `previous_generation`: prepared, not
    /// yet committed.
    fn receipt_of(
        bundle: &Bundle,
        policy: &[u8],
        transaction: &str,
        previous_generation: Option<String>,
    ) -> InstallResult {
        InstallResult {
            schema: RECEIPT_SCHEMA,
            provider: bundle.provider,
            transaction: transaction.to_owned(),
            generation: bundle.generation.clone(),
            source: bundle.source.clone(),
            artifacts: bundle.artifacts.clone(),
            runtime_contract: bundle.runtime_contract.clone(),
            policy_sha256: oer_tools_os_durable::sha256_bytes(policy),
            changed: previous_generation.as_deref() != Some(&bundle.generation),
            previous_generation,
            checks: vec![
                "imported-artifact-identity".to_owned(),
                "candidate-effective-policy".to_owned(),
                "published-owner-mode".to_owned(),
                "effective-policy".to_owned(),
                "finite-helper-capabilities".to_owned(),
            ],
            state: InstallState::Prepared,
            activation_committed: false,
            software_verified: false,
            hardware_acceptance_performed: false,
            primary_error: None,
            recovery_error: None,
        }
    }

    /// `receipt`, of the generation `current` names, once what is
    /// installed verified as it.
    fn verified(receipt: &mut InstallResult) {
        receipt.state = InstallState::SoftwareVerified;
        receipt.activation_committed = true;
        receipt.software_verified = true;
    }

    /// Whether the installed receipt names `generation`: none, one that
    /// does not parse (a write cut short) and one of another generation do
    /// not. Whether it proves it is [`installed_receipt`]'s to decide.
    fn receipt_names(fs: &dyn FileSystem, layout: &Layout, generation: &str) -> Result<bool> {
        match fs.read(&layout.state_root.join("receipt.json")) {
            Ok(bytes) => Ok(serde_json::from_slice::<InstallResult>(&bytes)
                .is_ok_and(|receipt| receipt.generation == generation)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// The receipt of `bundle`, whose policy is `policy`, installed and
    /// selected already, once what is installed verified as it.
    fn installed_again(bundle: &Bundle, policy: &[u8], transaction: &str) -> InstallResult {
        let mut receipt = receipt_of(bundle, policy, transaction, Some(bundle.generation.clone()));
        verified(&mut receipt);
        receipt.changed = false;
        receipt
    }

    /// `receipt`, once written; one that cannot be written leaves the
    /// installation committed and verified, and the next apply writes it.
    fn receipt_written(
        fs: &dyn FileSystem,
        layout: &Layout,
        mut receipt: InstallResult,
    ) -> InstallResult {
        if let Err(error) = write_receipt(fs, layout, &receipt) {
            receipt.state = InstallState::RecoveryRequired;
            receipt.primary_error = Some(error.to_string());
        }
        receipt
    }

    /// The manifest the installed `generation` keeps, as it was written.
    fn generation_manifest(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        generation: &str,
    ) -> Result<Bundle> {
        let path = layout.generations().join(generation).join("bundle.json");
        require_secure_file(fs, layout, &path, 0o444)?;
        if fs.metadata(&path)?.len > MAX_MANIFEST_BYTES {
            return Err("installed generation manifest is too large".into());
        }
        let bundle: Bundle = serde_json::from_slice(&fs.read(&path)?)?;
        validate_bundle(&bundle, provider, &bundle.operator)?;
        if bundle.generation != generation {
            return Err("installed generation manifest names another generation".into());
        }
        Ok(bundle)
    }

    /// Back out `generation`, which a run cut after its commit selected and
    /// which `failed` to verify, as the in-run rollback does. When every
    /// stable entry and the policy is `generation`'s, as its `manifest`
    /// proves, or already the earlier generation's (a back-out cut short),
    /// the earlier generation's are put back from its directory, or, with
    /// no earlier generation, they are removed. Then `current` is switched
    /// back to the generation the receipt proves, or removed when there is
    /// none, and the generation is removed. Entries it cannot prove are
    /// left, and the installation is classified as usual, which names each.
    fn back_out(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        generation: &str,
        manifest: Option<&Bundle>,
        failed: &(dyn std::error::Error + Send + Sync),
        effects: &mut impl Effects,
    ) -> Result<ExistingInstallation> {
        let earlier = earlier_generation(fs, layout, provider)?;
        let proven = match manifest {
            Some(installed) => {
                backed_out_entries(fs, layout, provider, installed, earlier.as_ref())?
            }
            None => false,
        };
        if proven {
            put_back(fs, layout, provider, earlier.as_ref(), effects)?;
        }
        match &earlier {
            Some((earlier, _)) => switch_current(fs, layout, earlier)?,
            None => fs.remove_file(&layout.current())?,
        }
        fs.remove_dir_all(&layout.generations().join(generation))?;
        eprintln!(
            "fixture: generation {generation}, which a run cut after its commit selected, does \
             not verify ({failed}); it is removed, and {} is selected again",
            earlier
                .as_ref()
                .map_or("no generation", |(earlier, _)| earlier.as_str())
        );
        if proven {
            Ok(match earlier {
                Some((earlier, _)) => ExistingInstallation::Versioned(earlier),
                None => ExistingInstallation::Fresh,
            })
        } else {
            classify_existing(fs, layout, provider)
        }
    }

    /// Whether every stable entry and the policy is absent, `installed`'s
    /// (the generation backed out, by its manifest) or `earlier`'s (by its
    /// receipt): the entries a back-out may put back or remove.
    fn backed_out_entries(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        installed: &Bundle,
        earlier: Option<&(String, InstallResult)>,
    ) -> Result<bool> {
        for spec in provider.artifact_specs() {
            let target = Path::new(spec.target);
            let parent = target.parent().ok_or("stable target has no parent")?;
            require_existing_secure_parent(fs, layout, parent)?;
            // The entry itself, not what a link there names: a link that
            // names nothing is an entry, as the install's own check reads it.
            match fs.symlink_metadata(target) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
            let of = |artifacts: &[Artifact]| {
                artifacts
                    .iter()
                    .find(|artifact| artifact.role == spec.role)
                    .map(|artifact| entry_is(fs, layout, target, artifact))
                    .transpose()
                    .map(|is| is == Some(true))
            };
            let earlier_one = match earlier {
                Some((_, receipt)) => of(&receipt.artifacts)?,
                None => false,
            };
            if !of(&installed.artifacts)? && !earlier_one {
                return Ok(false);
            }
        }
        let policy = layout.policy(provider);
        require_existing_secure_parent(
            fs,
            layout,
            policy.parent().ok_or("policy target has no parent")?,
        )?;
        match fs.symlink_metadata(&policy) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
            Ok(metadata) if metadata.kind == Kind::File => {
                require_secure_file(fs, layout, &policy, 0o440)?;
                let digest = oer_tools_os_durable::sha256_bytes(&fs.read(&policy)?);
                Ok(
                    digest == oer_tools_os_durable::sha256_bytes(&policy_bytes(installed)?)
                        || earlier.is_some_and(|(_, receipt)| digest == receipt.policy_sha256),
                )
            }
            Ok(_) => Ok(false),
        }
    }

    /// Whether the stable entry `target` is `artifact`'s: a launcher by its
    /// owner, mode and digest, any other a link to `current`.
    fn entry_is(
        fs: &dyn FileSystem,
        layout: &Layout,
        target: &Path,
        artifact: &Artifact,
    ) -> Result<bool> {
        let metadata = fs.symlink_metadata(target)?;
        if artifact.role.is_launcher() {
            Ok(metadata.kind == Kind::File
                && metadata.uid == layout.expected_uid
                && metadata.gid == layout.expected_gid
                && metadata.mode & 0o777 == artifact.mode
                && oer_tools_os_durable::sha256_bytes(&fs.read(target)?) == artifact.sha256)
        } else {
            Ok(metadata.kind == Kind::Link
                && fs.read_link(target)? == layout.current().join(&artifact.file_name))
        }
    }

    /// Put back `earlier`'s stable entries and policy from its directory,
    /// each written beside its path and renamed over it, and remove the
    /// entries of roles it lacks; with no earlier generation, remove every
    /// stable entry and the policy.
    fn put_back(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        earlier: Option<&(String, InstallResult)>,
        effects: &mut impl Effects,
    ) -> Result<()> {
        let policy = layout.policy(provider);
        let Some((generation, receipt)) = earlier else {
            for target in provider
                .artifact_specs()
                .iter()
                .map(|spec| Path::new(spec.target))
                .chain([policy.as_path()])
            {
                match fs.remove_file(target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            return effects.validate_effective(layout);
        };
        let directory = layout.generations().join(generation);
        for (index, spec) in provider.artifact_specs().iter().enumerate() {
            let target = Path::new(spec.target);
            match receipt
                .artifacts
                .iter()
                .find(|artifact| artifact.role == spec.role)
            {
                Some(artifact) if spec.role.is_launcher() => replace_from(
                    fs,
                    layout,
                    &directory.join(&artifact.file_name),
                    target,
                    artifact.mode,
                    &format!("back-out-{index}"),
                )?,
                Some(artifact) => atomic_symlink(
                    fs,
                    &layout.current().join(&artifact.file_name),
                    target,
                    &format!("back-out-{index}"),
                )?,
                None => match fs.remove_file(target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                },
            }
        }
        let earlier_policy = directory.join("sudoers.policy");
        if oer_tools_os_durable::sha256_bytes(
            &fs.read(&earlier_policy)
                .map_err(|error| format!("{}: {error}", earlier_policy.display()))?,
        ) != receipt.policy_sha256
        {
            return Err(format!(
                "the earlier generation's policy {} is not the one its receipt names",
                earlier_policy.display()
            )
            .into());
        }
        replace_from(
            fs,
            layout,
            &earlier_policy,
            &policy,
            0o440,
            "back-out-policy",
        )?;
        effects.validate_effective(layout)
    }

    /// Copy `source` beside `target` as a temporary of `uid`, `gid` and
    /// `mode`, renamed over it.
    fn replace_from(
        fs: &dyn FileSystem,
        layout: &Layout,
        source: &Path,
        target: &Path,
        mode: u32,
        name: &str,
    ) -> Result<()> {
        let parent = target.parent().ok_or("restore target has no parent")?;
        let temporary = parent.join(format!("{TEMPORARY}{name}"));
        match fs.remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs.copy(source, &temporary)?;
        set_owner_mode(
            fs,
            &temporary,
            layout.expected_uid,
            layout.expected_gid,
            mode,
        )?;
        require_secure_file(fs, layout, &temporary, mode)?;
        fs.rename(&temporary, target)?;
        Ok(())
    }

    /// The generation the installed receipt proves, with that receipt,
    /// before the one `current` names: none when there is no receipt, or
    /// one cut short. A receipt whose generation no longer verifies is
    /// refused with its remedy.
    fn earlier_generation(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
    ) -> Result<Option<(String, InstallResult)>> {
        let path = layout.state_root.join("receipt.json");
        match fs.read(&path) {
            Ok(bytes) => match serde_json::from_slice::<InstallResult>(&bytes) {
                Ok(receipt) => {
                    let receipt = installed_receipt(fs, layout, provider, &receipt.generation)
                        .map_err(|error| {
                            format!(
                                "the receipt {} names generation {}, whose directory {} is \
                                 missing or does not verify ({error}): remove the receipt, and \
                                 the next apply installs as a fresh installation",
                                path.display(),
                                receipt.generation,
                                layout.generations().join(&receipt.generation).display()
                            )
                        })?;
                    Ok(Some((receipt.generation.clone(), receipt)))
                }
                Err(_) => Ok(None),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Remove what runs cut short left under the installation lock: their
    /// transaction directories (backups and candidates of no later use)
    /// and their temporaries, named `.open-radio-*`, beside the stable
    /// paths, the policy and `current`.
    ///
    /// The installation lock is one for every provider
    /// (`/var/lib/open-radio/fixture/install.lock`), so no other run is
    /// writing these temporaries now, and the prefix is the installer's
    /// alone: nothing else in this repository names a file with it. A
    /// directory of that name is refused, naming it, for a person to
    /// remove.
    fn remove_leftovers(fs: &dyn FileSystem, layout: &Layout, provider: Provider) -> Result<()> {
        for leftover in fs.read_dir(&layout.transactions())? {
            fs.remove_dir_all(&layout.transactions().join(leftover))?;
        }
        let policy = layout.policy(provider);
        let mut directories = vec![layout.state_root.clone()];
        for target in provider
            .artifact_specs()
            .iter()
            .map(|spec| Path::new(spec.target))
            .chain([policy.as_path()])
        {
            let parent = target.parent().ok_or("stable target has no parent")?;
            if !directories.iter().any(|directory| directory == parent) {
                directories.push(parent.to_owned());
            }
        }
        for directory in directories {
            match fs.symlink_metadata(&directory) {
                Ok(_) => require_existing_secure_parent(fs, layout, &directory)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
            for name in fs.read_dir(&directory)? {
                if name
                    .to_str()
                    .is_some_and(|name| name.starts_with(TEMPORARY))
                {
                    let path = directory.join(name);
                    if fs.symlink_metadata(&path)?.kind == Kind::Directory {
                        return Err(format!(
                            "{} is a directory named as the fixture installer's temporaries: \
                             remove it",
                            path.display()
                        )
                        .into());
                    }
                    fs.remove_file(&path)?;
                }
            }
        }
        Ok(())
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

    /// Write the generation of `bundle` from `source` into its directory,
    /// at 0700 while it is written, then read-only (0555). One there, which
    /// `current` does not name, is an earlier run's, whole or cut: it is
    /// removed and written again. An error, in its writing or in its checks
    /// after, removes what this run wrote.
    fn import_generation(
        fs: &dyn FileSystem,
        layout: &Layout,
        source: &impl Prepared,
        bundle: &Bundle,
        policy: &[u8],
        operator_uid: u32,
    ) -> Result<PathBuf> {
        let final_path = layout.generations().join(&bundle.generation);
        match fs.symlink_metadata(&final_path) {
            Ok(_) => fs.remove_dir_all(&final_path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs.create_dir(&final_path)?;
        let written = write_generation(
            fs,
            layout,
            &final_path,
            source,
            bundle,
            policy,
            operator_uid,
        )
        .and_then(|()| verify_generation(fs, layout, &final_path, &bundle.artifacts))
        .and_then(|()| require_secure_file(fs, layout, &final_path.join("sudoers.policy"), 0o440))
        .and_then(|()| require_secure_file(fs, layout, &final_path.join("bundle.json"), 0o444));
        if let Err(error) = written {
            return Err(match fs.remove_dir_all(&final_path) {
                Ok(()) => error,
                Err(removal) => format!(
                    "{error}; the generation it began, {}, was not removed: {removal}",
                    final_path.display()
                )
                .into(),
            });
        }
        Ok(final_path)
    }

    /// The generation's files in its new directory `generation`: its
    /// artifacts, its policy and its manifest, the directory made
    /// read-only last.
    fn write_generation(
        fs: &dyn FileSystem,
        layout: &Layout,
        generation: &Path,
        source: &impl Prepared,
        bundle: &Bundle,
        policy: &[u8],
        operator_uid: u32,
    ) -> Result<()> {
        set_owner_mode(
            fs,
            generation,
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
            let destination = generation.join(&artifact.file_name);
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
        write_file(
            fs,
            &generation.join("sudoers.policy"),
            policy,
            0o440,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        // Its own manifest, from which an apply after a run cut past its
        // commit writes its receipt again.
        write_json(
            fs,
            &generation.join("bundle.json"),
            bundle,
            0o444,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        fs.set_mode(generation, 0o555)?;
        Ok(())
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
        if let Some(generation) = read_current(fs, layout)?
            && !receipt_names(fs, layout, &generation)?
        {
            return Err(format!(
                "generation {generation}, which `current` selects, has no receipt, as a run cut \
                 after its commit leaves it: run `cargo stand fixture install --provider \
                 {provider}`, whose apply writes its receipt again first, or selects the earlier \
                 generation again when it does not verify"
            )
            .into());
        }
        let installed = installed_state(fs, layout, provider)?;
        refuse_unproven(
            provider,
            unproven_stable(fs, layout, provider, borrowed(&installed))?,
        )?;
        Ok(existing_of(installed))
    }

    /// [`inspect_existing`], the policy included: as root.
    fn classify_existing(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
    ) -> Result<ExistingInstallation> {
        let installed = installed_state(fs, layout, provider)?;
        refuse_unproven(
            provider,
            unproven(fs, layout, provider, borrowed(&installed))?,
        )?;
        Ok(existing_of(installed))
    }

    /// The generation `current` names with the receipt that proves it,
    /// once the directories above it are safe; none before a first commit.
    fn installed_state(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
    ) -> Result<Option<(String, InstallResult)>> {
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
        read_current(fs, layout)?
            .map(|generation| {
                let receipt = installed_receipt(fs, layout, provider, &generation)?;
                Ok((generation, receipt))
            })
            .transpose()
    }

    fn borrowed(installed: &Option<(String, InstallResult)>) -> Option<(&str, &InstallResult)> {
        installed
            .as_ref()
            .map(|(generation, receipt)| (generation.as_str(), receipt))
    }

    fn existing_of(installed: Option<(String, InstallResult)>) -> ExistingInstallation {
        match installed {
            Some((generation, _)) => ExistingInstallation::Versioned(generation),
            None => ExistingInstallation::Fresh,
        }
    }

    /// Every stable path and the policy that `installed`, the generation
    /// `current` names and its receipt, does not prove the installer's,
    /// each with its remedy: what a run cut before its commit leaves.
    /// Reads the policy, so it runs as root.
    pub(crate) fn unproven(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        installed: Option<(&str, &InstallResult)>,
    ) -> Result<Vec<String>> {
        let mut unproven = unproven_stable(fs, layout, provider, installed)?;
        let policy = layout.policy(provider);
        require_existing_secure_parent(
            fs,
            layout,
            policy.parent().ok_or("policy target has no parent")?,
        )?;
        match fs.symlink_metadata(&policy) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if installed.is_some() {
                    return Err(format!(
                        "partial or inconsistent fixture installation: the installed policy {} \
                         is missing",
                        policy.display()
                    )
                    .into());
                }
            }
            Err(error) => return Err(error.into()),
            Ok(metadata) if metadata.kind == Kind::File => {
                require_secure_file(fs, layout, &policy, 0o440)?;
                match installed {
                    None => unproven.push(format!(
                        "unmanaged fixture policy {}: remove it",
                        policy.display()
                    )),
                    Some((generation, receipt)) => {
                        if oer_tools_os_durable::sha256_bytes(&fs.read(&policy)?)
                            != receipt.policy_sha256
                        {
                            unproven.push(format!(
                                "installed fixture policy {} is not the installed generation's: \
                                 copy {} over it",
                                policy.display(),
                                layout
                                    .generations()
                                    .join(generation)
                                    .join("sudoers.policy")
                                    .display()
                            ));
                        }
                    }
                }
            }
            Ok(_) => return Err("fixture sudoers policy is not a regular file".into()),
        }
        Ok(unproven)
    }

    /// Every stable path that `installed` does not prove the installer's,
    /// each with its remedy, without accessing sudoers.
    fn unproven_stable(
        fs: &dyn FileSystem,
        layout: &Layout,
        provider: Provider,
        installed: Option<(&str, &InstallResult)>,
    ) -> Result<Vec<String>> {
        let mut unproven = Vec::new();
        for spec in provider.artifact_specs() {
            let target = PathBuf::from(spec.target);
            let parent = target.parent().ok_or("stable target has no parent")?;
            match fs.symlink_metadata(parent) {
                Ok(_) => require_existing_secure_parent(fs, layout, parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let artifact = installed.and_then(|(_, receipt)| {
                receipt
                    .artifacts
                    .iter()
                    .find(|artifact| artifact.role == spec.role)
            });
            let metadata = match fs.symlink_metadata(&target) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if artifact.is_some() {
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
            let (Some(artifact), Some((generation, _))) = (artifact, installed) else {
                unproven.push(format!(
                    "unmanaged fixture file {}: remove it",
                    target.display()
                ));
                continue;
            };
            let installed_copy = layout.generations().join(generation).join(spec.name);
            if spec.role.is_launcher() && metadata.kind != Kind::File {
                // A link (one that names nothing too) or another entry where
                // the launcher was: never followed, never replaced.
                unproven.push(format!(
                    "installed launcher {} is not a regular file: remove it and copy {} to its \
                     place",
                    target.display(),
                    installed_copy.display()
                ));
            } else if spec.role.is_launcher() {
                require_secure_file(fs, layout, &target, spec.mode)?;
                if oer_tools_os_durable::sha256_bytes(&fs.read(&target)?) != artifact.sha256 {
                    unproven.push(format!(
                        "installed launcher identity mismatch at {}: copy {} over it",
                        target.display(),
                        installed_copy.display()
                    ));
                }
            } else if metadata.kind != Kind::Link
                || fs.read_link(&target)? != layout.current().join(spec.name)
            {
                unproven.push(format!(
                    "fixture stable path {} does not select the installed generation: make it a \
                     symbolic link to {}",
                    target.display(),
                    layout.current().join(spec.name).display()
                ));
            }
        }
        Ok(unproven)
    }

    /// The refusal of an installation that holds `unproven` paths.
    pub(crate) fn refuse_unproven(provider: Provider, unproven: Vec<String>) -> Result<()> {
        if unproven.is_empty() {
            return Ok(());
        }
        Err(format!(
            "the installation of provider {provider} holds files it cannot prove it wrote, as a \
             run cut short leaves them: {}; then run `cargo stand fixture install --provider \
             {provider}` again",
            unproven.join("; ")
        )
        .into())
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
        plan: &Transaction,
    ) -> Result<()> {
        for artifact in &plan.bundle.artifacts {
            let target = layout.stable_target(artifact);
            let parent = target.parent().ok_or("stable target has no parent")?;
            require_existing_secure_parent(fs, layout, parent)?;
            if artifact.role.is_launcher() {
                let bytes = fs.read(
                    &layout
                        .generations()
                        .join(&plan.bundle.generation)
                        .join(&artifact.file_name),
                )?;
                let temporary = parent.join(format!(
                    "{TEMPORARY}launcher-{}.{}",
                    plan.provider, plan.transaction
                ));
                write_file(
                    fs,
                    &temporary,
                    &bytes,
                    artifact.mode,
                    layout.expected_uid,
                    layout.expected_gid,
                )?;
                fs.rename(&temporary, &target)?;
            } else {
                let link_target = layout.current().join(&artifact.file_name);
                atomic_symlink(fs, &link_target, &target, &plan.transaction)?;
            }
        }
        Ok(())
    }

    fn publish_policy(
        fs: &dyn FileSystem,
        layout: &Layout,
        plan: &Transaction,
        candidate: &Path,
    ) -> Result<()> {
        let policy = layout.policy(plan.provider);
        let parent = policy.parent().ok_or("policy path has no parent")?;
        require_existing_secure_parent(fs, layout, parent)?;
        let temporary = parent.join(format!("{TEMPORARY}{}.{}", plan.provider, plan.transaction));
        let bytes = fs.read(candidate)?;
        write_file(
            fs,
            &temporary,
            &bytes,
            0o440,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        require_secure_file(fs, layout, &temporary, 0o440)?;
        fs.rename(&temporary, &policy)?;
        Ok(())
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

    fn rollback(
        fs: &dyn FileSystem,
        layout: &Layout,
        plan: &Transaction,
        effects: &mut impl Effects,
    ) -> Result<()> {
        effects.checkpoint(Stage::Rollback)?;
        if let Some(previous) = &plan.previous_current {
            switch_current(fs, layout, previous)?;
        } else if fs.symlink_metadata(&layout.current()).is_ok() {
            fs.remove_file(&layout.current())?;
        }
        let transaction = layout.transactions().join(&plan.transaction);
        for (index, (artifact, backup)) in plan
            .bundle
            .artifacts
            .iter()
            .zip(&plan.stable_backups)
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
            &layout.policy(plan.provider),
            &transaction,
            &plan.policy_backup,
            "restore-policy",
        )?;
        effects.validate_effective(layout)?;
        remove_transaction(fs, layout, plan)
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
        let temporary = parent.join(format!("{TEMPORARY}{temporary_name}"));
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
        Ok(())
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

    fn write_receipt(fs: &dyn FileSystem, layout: &Layout, result: &InstallResult) -> Result<()> {
        write_json(
            fs,
            &layout
                .receipts()
                .join(format!("{}.json", result.generation)),
            result,
            0o444,
            layout.expected_uid,
            layout.expected_gid,
        )?;
        write_json(
            fs,
            &layout.state_root.join("receipt.json"),
            result,
            0o444,
            layout.expected_uid,
            layout.expected_gid,
        )
    }

    /// Remove the run's transaction directory: its backups and candidate.
    fn remove_transaction(fs: &dyn FileSystem, layout: &Layout, plan: &Transaction) -> Result<()> {
        let transaction = layout.transactions().join(&plan.transaction);
        if fs.metadata(&transaction).is_ok() {
            fs.remove_dir_all(&transaction)?;
        }
        Ok(())
    }

    fn write_json(
        fs: &dyn FileSystem,
        path: &Path,
        value: &impl Serialize,
        mode: u32,
        uid: u32,
        gid: u32,
    ) -> Result<()> {
        let mut bytes = serde_json::to_vec_pretty(value)?;
        bytes.push(b'\n');
        write_file(fs, path, &bytes, mode, uid, gid)
    }

    /// Write `bytes` to `path` plainly as a new file of `uid` and `gid` at
    /// `mode`: a file there is removed first, so the new one is made
    /// without following a link (`O_EXCL`).
    fn write_file(
        fs: &dyn FileSystem,
        path: &Path,
        bytes: &[u8],
        mode: u32,
        uid: u32,
        gid: u32,
    ) -> Result<()> {
        match fs.remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let mut file = fs.create_new(path, mode)?;
        file.write_all(bytes)?;
        set_owner_mode(fs, path, uid, gid, mode)
    }

    /// Point the symbolic link `path` at `target`: a new link beside it,
    /// renamed over it, so that a launcher resolving it never finds it
    /// missing.
    fn atomic_symlink(
        fs: &dyn FileSystem,
        target: &Path,
        path: &Path,
        identity: &str,
    ) -> Result<()> {
        let parent = path.parent().ok_or("symlink path has no parent")?;
        let temporary = parent.join(format!(
            "{TEMPORARY}{}",
            &identity[..identity.len().min(24)]
        ));
        let _ = fs.remove_file(&temporary);
        fs.create_symlink(target, &temporary)?;
        fs.rename(&temporary, path)?;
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
        let visudo = system_visudo()?;
        apply(
            &Host,
            &Layout::of(provider, 0, 0),
            provider,
            &HostBundle { path: bundle },
            operator,
            operator_uid,
            &mut RuntimeEffects { parent, visudo },
        )
    }

    pub(super) fn system_inspect(provider: Provider) -> Result<ExistingInstallation> {
        inspect_existing(&Host, &Layout::of(provider, 0, 0), provider)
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
