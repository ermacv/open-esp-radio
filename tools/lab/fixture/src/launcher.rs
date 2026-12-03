//! Fixed provider launchers bind a lease and committed generation before exec.

use std::process::ExitCode;

use crate::{ArtifactRole, Provider};

/// The provider lease's handoff from a fixed launcher to its helper.
#[cfg(target_os = "linux")]
mod handoff {
    use oer_tools_os_process::launch_handoff::LaunchHandoff;

    pub(super) const BOUND: &str = "OPEN_RADIO_GENERATION_BOUND";
    pub(super) const DIRECTORY: &str = "OPEN_RADIO_GENERATION_DIR";
    pub(super) const LEASE: LaunchHandoff = LaunchHandoff {
        descriptor: 9,
        marker: BOUND,
        environment: &[BOUND, DIRECTORY],
    };
}

#[derive(Clone, Copy)]
pub enum LaunchTarget {
    Network,
    Probe,
}

impl LaunchTarget {
    pub(crate) fn provider(self) -> Provider {
        match self {
            Self::Network | Self::Probe => Provider::LinuxNet,
        }
    }

    pub(crate) fn role(self) -> ArtifactRole {
        match self {
            Self::Network => ArtifactRole::NetworkHelper,
            Self::Probe => ArtifactRole::ProbeHelper,
        }
    }

    /// Installed path of this target's fixed launcher.
    fn launcher(self) -> &'static str {
        let role = match self {
            Self::Network => ArtifactRole::NetworkLauncher,
            Self::Probe => ArtifactRole::ProbeLauncher,
        };
        self.provider()
            .artifact_specs()
            .iter()
            .find(|spec| spec.role == role)
            .map(|spec| spec.target)
            .expect("every launch target installs its fixed launcher")
    }

    fn marker(self) -> &'static str {
        match self {
            Self::Network => "linux-net",
            Self::Probe => "linux-net-probe",
        }
    }
}

pub fn main(target: LaunchTarget) -> ExitCode {
    match launch(target) {
        Ok(never) => match never {},
        Err(error) => {
            eprintln!("fixture operational admission: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Enter a helper that runs only through its fixed launcher.
///
/// A direct invocation re-enters through the installed launcher and does not
/// return on success. Under the launcher, this adopts the provider lease it
/// passed; keep the returned file for the helper's lifetime. Call this first
/// in `main`.
#[cfg(target_os = "linux")]
pub fn enter(target: LaunchTarget) -> crate::Result<std::fs::File> {
    use std::os::unix::process::CommandExt as _;

    if std::env::var(handoff::BOUND).as_deref() != Ok(target.marker()) {
        // EXEC: this process becomes the installed launcher and starts no
        // child.
        let error = std::process::Command::new(target.launcher())
            .args(std::env::args_os().skip(1))
            .exec();
        return Err(format!("{}: {error}", target.launcher()).into());
    }
    adopt_lease(target)
}

#[cfg(target_os = "linux")]
fn adopt_lease(target: LaunchTarget) -> crate::Result<std::fs::File> {
    let file = handoff::LEASE.adopt(target.marker())?;
    let provider = target.provider().as_str();
    held_lease(
        file,
        std::path::Path::new(&format!(
            "/var/lib/open-radio/fixture/{provider}/session.lock"
        )),
        0,
        0,
    )
}

/// The inherited `file`, held to the provider's persistent lease at
/// `path` (owned by `uid` and `gid`, mode 0644) under its shared lock. The
/// lock's own check holds the descriptor to `path`: the file `path` itself
/// names, by device and inode, not through a symbolic link.
#[cfg(target_os = "linux")]
fn held_lease(
    file: std::fs::File,
    path: &std::path::Path,
    uid: u32,
    gid: u32,
) -> crate::Result<std::fs::File> {
    use std::os::unix::fs::MetadataExt as _;

    let metadata = file.metadata()?;
    if !metadata.file_type().is_file()
        || metadata.uid() != uid
        || metadata.gid() != gid
        || metadata.mode() & 0o777 != 0o644
    {
        return Err("inherited provider lease has unsafe ownership or mode".into());
    }
    // The shared lock stays with the inherited descriptor.
    Ok(oer_tools_os_process::lock::FileLock::try_lock(
        file,
        path,
        oer_tools_os_process::lock::Mode::Shared,
        oer_tools_os_process::lock::Moved::Fixed,
    )?
    .ok_or("the provider lease is being updated")?
    .into_file())
}

#[cfg(target_os = "linux")]
fn launch(target: LaunchTarget) -> crate::Result<std::convert::Infallible> {
    use std::os::unix::process::CommandExt as _;

    let lease = super::admit_system(target.provider())?;
    if matches!(target, LaunchTarget::Network) {
        // The shell delegates to these immutable artifacts of the same
        // generation; admit their bytes before any network mutation.
        for role in [
            ArtifactRole::NetworkClient,
            ArtifactRole::Udhcpc,
            ArtifactRole::UdhcpcProvenance,
        ] {
            lease.artifact(role)?;
        }
    }
    let helper = lease.artifact(target.role())?;
    handoff::LEASE.pass(lease.file())?;
    // EXEC: this process becomes the helper, which keeps the lease it was
    // passed; it starts no child.
    let error = std::process::Command::new(&helper)
        .args(std::env::args_os().skip(1))
        .env(handoff::BOUND, target.marker())
        .env(handoff::DIRECTORY, lease.generation())
        .exec();
    Err(error.into())
}

#[cfg(not(target_os = "linux"))]
fn launch(_target: LaunchTarget) -> crate::Result<std::convert::Infallible> {
    Err("Linux fixture launcher requires Linux".into())
}

#[cfg(test)]
mod tests {
    use super::LaunchTarget;
    use crate::ArtifactRole;

    #[cfg(target_os = "linux")]
    #[test]
    fn an_inherited_descriptor_that_is_not_the_file_at_the_lease_s_path_is_refused() {
        use std::{fs, os::unix::fs::PermissionsExt as _};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.lock");
        let lease = |path: &std::path::Path| {
            fs::write(path, b"").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
            fs::File::open(path).unwrap()
        };
        let uid = rustix::process::geteuid().as_raw();
        let gid = rustix::process::getegid().as_raw();
        assert!(super::held_lease(lease(&path), &path, uid, gid).is_ok());

        // Another file now has the lease's name.
        let inherited = lease(&path);
        let other = directory.path().join("other");
        lease(&other);
        fs::rename(&other, &path).unwrap();
        let error = super::held_lease(inherited, &path, uid, gid).unwrap_err();
        assert!(error.to_string().contains("removed or replaced"), "{error}");

        // The lease's name is a symbolic link to the inherited file.
        let target = directory.path().join("target");
        let inherited = lease(&target);
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let error = super::held_lease(inherited, &path, uid, gid).unwrap_err();
        assert!(error.to_string().contains("symbolic link"), "{error}");
    }

    #[test]
    fn every_target_enters_through_its_installed_launcher() {
        for target in [LaunchTarget::Network, LaunchTarget::Probe] {
            let launcher = target.launcher();
            let spec = target
                .provider()
                .artifact_specs()
                .iter()
                .find(|spec| spec.target == launcher)
                .unwrap();
            assert!(spec.role.is_launcher());
            assert_ne!(spec.role, ArtifactRole::NetworkHelper);
        }
    }
}
