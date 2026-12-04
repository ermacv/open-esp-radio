//! `cargo stand fixture install`: offline planning and unprivileged
//! preparation of a Linux fixture software bundle, then the foreground sudo
//! handoff to the privileged installer under a maintenance lease of the
//! fixture.

use std::path::Path;

use oer_tools_lab_fixture::{INSTALLER_BINARY, Provider, build_plan, inspect_system, prepare};

use crate::Result;

/// Plan or prepare the bundle and hand it to the installer; the build's
/// programs start under `parent`.
pub(crate) fn run(
    parent: oer_tools_os_process::Parent,
    root: &Path,
    provider: Provider,
    dry_run: bool,
) -> Result<()> {
    let plan = build_plan(&oer_tools_os_durable::Host, root, provider)?;
    if dry_run {
        let mut preview = serde_json::to_value(&plan)?;
        let fields = preview
            .as_object_mut()
            .ok_or("fixture plan must be an object")?;
        fields.insert(
            "existing_installation".into(),
            serde_json::to_value(inspect_system(provider)?)?,
        );
        fields.insert(
            "pending_privileged_checks".into(),
            serde_json::json!([
                "existing sudoers policy presence, ownership and mode",
                "candidate and effective sudoers policy validation"
            ]),
        );
        println!("{}", serde_json::to_string_pretty(&preview)?);
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        require_unprivileged(rustix::process::geteuid().as_raw())?;
        // All downloads, patching and compilation happen without root, before
        // the installer takes terminal control for its narrow system writes.
        if provider == Provider::LinuxNet {
            oer_tools_lab_fixture::hostapd::build(parent, root)?;
            oer_tools_lab_fixture::udhcpc::build(parent, root)?;
        }

        let provider_binaries: &[&str] = match provider {
            Provider::LinuxNet => &[
                "open-radio-net-launcher",
                "open-radio-probe-launcher",
                "open-radio-probe",
                "open-radio-net-client",
            ],
        };
        let mut build = oer_tools_os_process::Program::new(
            oer_tools_repository_toolchain::cargo_program(parent),
        );
        build.current_dir(root).args([
            "build",
            "--locked",
            "-p",
            "oer-tools-lab-fixture-install",
            "-p",
            "oer-tools-lab-fixture-helpers",
        ]);
        for binary in provider_binaries {
            build.args(["--bin", binary]);
        }
        // The root workspace's own target directory: the binaries reuse
        // `target/debug` of every other root build.
        build
            .args(["--bin", INSTALLER_BINARY])
            .env("CARGO_TARGET_DIR", root.join("target"));
        oer_tools_os_process::run(parent, &mut build)?;
        let operator = current_operator(parent)?;
        let bundle = prepare(parent, root, provider, &operator)?;
        eprintln!(
            "stand: queueing for {}",
            oer_tools_lab_fixture::resource(provider)
        );
        let mut lease = install_lease(provider)?;
        // FOREGROUND: sudo needs the terminal (password echo, input and job
        // control), which a stub's child, the leader of a group of its own,
        // cannot read; so it runs in this foreground process group with
        // the terminal's standard streams, a child of this process, and no
        // stub covers this process's death for it. Its exit status is the
        // command's. Nothing stops it: a partial installation is worse than
        // a late one, so the wait reads no cancellation.
        let mut installer = oer_tools_os_process::Program::new("sudo");
        installer
            .arg(root.join("target/debug").join(INSTALLER_BINARY))
            .args(["--provider", provider.as_str(), "--bundle"])
            .arg(bundle);
        let status = installed(&mut installer)
            .map_err(|error| format!("cannot start the Linux fixture installer: {error}"))?;
        lease.release()?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (parent, root, provider, plan);
        Err("fixture installation requires Linux".into())
    }
}

/// Run the installer `program` to its end as a foreground child and answer
/// its status; the poll reads no cancellation.
#[cfg(target_os = "linux")]
fn installed(program: &mut oer_tools_os_process::Program) -> Result<std::process::ExitStatus> {
    let mut child = oer_tools_os_process::foreground::Child::spawn(
        program,
        oer_tools_os_process::grace::NOTHING_TO_RELEASE,
    )?;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(INSTALLER_POLL);
    }
}

/// How often the installer's end is looked for.
#[cfg(target_os = "linux")]
const INSTALLER_POLL: std::time::Duration = std::time::Duration::from_millis(200);

/// The lease for installing `provider`: stand maintenance of its fixture,
/// served before every waiting request; every run that uses the fixture is
/// preempted, its client told why, and the lease is granted once they ended.
#[cfg(target_os = "linux")]
fn install_lease(provider: Provider) -> Result<oer_tools_lab_client::client::Client> {
    let owner = oer_tools_lab_client::owner::from_environment()?.to_string();
    let mut client = crate::service::client()?;
    client.acquire(
        oer_tools_lab_client::protocol::LeaseRequest {
            owner: owner.clone(),
            work: format!("fixture install --provider {}", provider.as_str()),
            scenarios: Vec::new(),
            run: None,
            claims: vec![oer_tools_lab_records::claims::Claim::exclusive(
                oer_tools_lab_fixture::resource(provider),
            )],
            maintenance: Some(format!(
                "fixture maintenance: {} install by {owner}",
                provider.as_str()
            )),
            divisible: false,
        },
        &mut |message| eprintln!("stand: {message}"),
    )?;
    Ok(client)
}

/// The name of the user running this command; `/usr/bin/id` starts under
/// `parent`.
#[cfg(target_os = "linux")]
fn current_operator(parent: oer_tools_os_process::Parent) -> Result<String> {
    let mut command = oer_tools_os_process::Program::new("/usr/bin/id");
    command.arg("-un");
    let output =
        oer_tools_os_process::output(parent, &mut command, std::time::Duration::from_secs(5))?;
    if !output.status.success() {
        return Err("cannot resolve the non-root fixture operator".into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[cfg(target_os = "linux")]
fn require_unprivileged(uid: u32) -> Result<()> {
    if uid == 0 {
        return Err(
            "run cargo stand fixture install as the non-root operator; sudo is used only for the final apply"
                .into(),
        );
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn elevated_invocation_is_rejected_before_preparation() {
        assert!(super::require_unprivileged(0).is_err());
        assert!(super::require_unprivileged(1000).is_ok());
    }
}
