use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};

use super::{
    Artifact, ArtifactRole, ArtifactState, BUNDLE_SCHEMA, Bundle, InstallPlan, Provider,
    SourceIdentity, model::PlannedArtifact,
};
use crate::Result;
use oer_tools_os_process::Parent;

/// `provider`'s plan for the checkout at `root` in `fs`: which artifacts
/// are there to prepare.
pub fn build_plan(
    fs: &dyn oer_tools_os_durable::FileSystem,
    root: &Path,
    provider: Provider,
) -> Result<InstallPlan> {
    let artifacts = provider
        .artifact_specs()
        .iter()
        .map(|artifact| {
            let source = root.join(artifact.source);
            PlannedArtifact {
                role: artifact.role,
                state: if fs
                    .metadata(&source)
                    .is_ok_and(|source| source.kind == oer_tools_os_durable::Kind::File)
                {
                    ArtifactState::PresentUnverified
                } else {
                    ArtifactState::Missing
                },
                source,
                target: artifact.target.into(),
            }
        })
        .collect();
    let build_steps = match provider {
        Provider::LinuxNet => vec![
            "cargo stand fixture build-hostapd".to_owned(),
            "cargo stand fixture build-udhcpc".to_owned(),
            "cargo build --locked -p oer-tools-lab-fixture-install -p oer-tools-lab-fixture-helpers --bin open-radio-net-launcher --bin open-radio-net-client --bin open-radio-probe-launcher --bin open-radio-probe --bin open-radio-fixture-install".to_owned(),
        ],
    };
    Ok(InstallPlan {
        schema: 1,
        provider,
        artifacts,
        build_steps,
        authorization_boundary: "foreground sudo exec after unprivileged preparation".to_owned(),
        activation_boundary: "root-owned generation switch after candidate policy validation"
            .to_owned(),
        readonly_verification: vec![
            "imported artifact bytes and modes".to_owned(),
            "effective sudoers policy".to_owned(),
            "finite helper capabilities".to_owned(),
        ],
        automatic_hardware_checks: false,
        allowed_bluetooth_adapters: Vec::new(),
    })
}

/// Prepare `provider`'s bundle; its helpers and Git start under `parent`.
/// The bundle is written plainly into its directory, named by its
/// generation. One there is an earlier run's: whole, it is kept; cut short
/// or changed, it is removed and written again. An error removes the part
/// this run wrote.
pub fn prepare(parent: Parent, root: &Path, provider: Provider, operator: &str) -> Result<PathBuf> {
    validate_operator(operator)?;
    let output = root.join("target/lab/fixture-install");
    fs::create_dir_all(&output)?;
    let lock = oer_tools_os_process::lock::FileLock::acquire(
        &output.join("prepare.lock"),
        oer_tools_os_process::lock::Mode::Exclusive,
        oer_tools_os_process::lock::Moved::Checkout,
    )?;

    let source = source_identity(parent, root)?;
    let mut artifacts = Vec::new();
    for spec in provider.artifact_specs() {
        let source_path = root.join(spec.source);
        let metadata = fs::symlink_metadata(&source_path).map_err(|error| {
            format!(
                "prepared artifact {} is unavailable: {error}",
                source_path.display()
            )
        })?;
        if !metadata.file_type().is_file() {
            return Err(format!(
                "prepared artifact is not a regular file: {}",
                source_path.display()
            )
            .into());
        }
        let bytes = fs::read(&source_path)?;
        artifacts.push(Artifact {
            role: spec.role,
            file_name: spec.name.to_owned(),
            target: spec.target.into(),
            size_bytes: bytes.len() as u64,
            sha256: oer_tools_os_durable::sha256_bytes(&bytes),
            mode: spec.mode,
        });
    }
    let mut bundle = Bundle {
        schema: BUNDLE_SCHEMA,
        provider,
        generation: String::new(),
        operator: operator.to_owned(),
        source,
        runtime_contract: provider.runtime_contract().to_owned(),
        allowed_bluetooth_adapters: Vec::new(),
        artifacts,
    };
    bundle.generation = bundle_identity(&bundle)?;
    let bundles = output.join(provider.as_str());
    let final_directory = bundles.join(&bundle.generation);
    if final_directory.exists() {
        match validate_existing_bundle(parent, &final_directory, &bundle) {
            Ok(()) => {
                lock.release()?;
                return Ok(final_directory);
            }
            Err(error) => {
                eprintln!(
                    "fixture: writing the bundle {} again: {error}",
                    final_directory.display()
                );
                fs::remove_dir_all(&final_directory)?;
            }
        }
    }
    fs::create_dir_all(&bundles)?;
    fs::create_dir(&final_directory)?;
    if let Err(error) = write_bundle(parent, root, &final_directory, &bundle) {
        return Err(match fs::remove_dir_all(&final_directory) {
            Ok(()) => error,
            Err(removal) => format!(
                "{error}; the bundle it began, {}, was not removed: {removal}",
                final_directory.display()
            )
            .into(),
        });
    }
    lock.release()?;
    Ok(final_directory)
}

/// Write `bundle`, prepared from the checkout at `root`, into its new
/// `directory`: each artifact copied and checked against the digest the
/// bundle names, the helpers' contracts checked, then the manifest.
fn write_bundle(parent: Parent, root: &Path, directory: &Path, bundle: &Bundle) -> Result<()> {
    let artifact_directory = directory.join("artifacts");
    fs::create_dir(&artifact_directory)?;
    for (spec, artifact) in bundle
        .provider
        .artifact_specs()
        .iter()
        .zip(&bundle.artifacts)
    {
        let source_path = root.join(spec.source);
        let destination = artifact_directory.join(spec.name);
        let (size, digest) = copy_and_hash(&source_path, &destination)?;
        if size != artifact.size_bytes || digest != artifact.sha256 {
            return Err(format!(
                "prepared artifact changed during preparation: {}",
                source_path.display()
            )
            .into());
        }
        fs::set_permissions(&destination, fs::Permissions::from_mode(spec.mode))?;
    }
    validate_prepared_contract(
        parent,
        bundle.provider,
        &artifact_directory,
        &bundle.artifacts,
    )?;
    write_json(&directory.join("bundle.json"), bundle)
}

fn validate_prepared_contract(
    parent: Parent,
    provider: Provider,
    directory: &Path,
    artifacts: &[Artifact],
) -> Result<()> {
    match provider {
        Provider::LinuxNet => {
            let hostapd = artifacts
                .iter()
                .find(|artifact| artifact.role == ArtifactRole::Hostapd)
                .ok_or("hostapd artifact missing")?;
            let provenance: serde_json::Value =
                serde_json::from_slice(&fs::read(directory.join("open-radio-hostapd.json"))?)?;
            if provenance
                .get("binary_sha256")
                .and_then(serde_json::Value::as_str)
                != Some(hostapd.sha256.as_str())
            {
                return Err("hostapd provenance does not identify the prepared binary".into());
            }
            let dhcp = artifacts
                .iter()
                .find(|a| a.role == ArtifactRole::Udhcpc)
                .ok_or("udhcpc artifact missing")?;
            let provenance: serde_json::Value =
                serde_json::from_slice(&fs::read(directory.join("udhcpc-provenance.json"))?)?;
            if provenance
                .get("binary_sha256")
                .and_then(serde_json::Value::as_str)
                != Some(dhcp.sha256.as_str())
                || provenance.get("applets") != Some(&serde_json::json!(["udhcpc"]))
            {
                return Err(
                    "udhcpc provenance does not identify the finite prepared applet".into(),
                );
            }
            require_capabilities(
                parent,
                Helper::Prepared,
                &directory.join("open-radio-net-client"),
                provider.runtime_contract(),
            )?;
            require_capabilities(
                parent,
                Helper::Prepared,
                &directory.join("open-radio-net"),
                provider.runtime_contract(),
            )
        }
    }
}

/// How long a helper may take to answer `capabilities`.
const CAPABILITIES_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Which helper answers `capabilities`: it names the refusal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Helper {
    /// One in a prepared bundle, before its installation.
    Prepared,
    /// One of an installed generation.
    Installed,
}

/// The `helper`'s runtime contract, `expected`: the thin line of its
/// start, whose answer [`capabilities`] decides.
pub(crate) fn require_capabilities(
    parent: Parent,
    which: Helper,
    helper: &Path,
    expected: &str,
) -> Result<()> {
    capabilities(
        which,
        helper,
        expected,
        oer_tools_os_process::output(
            parent,
            oer_tools_os_process::Program::new(helper).arg("capabilities"),
            CAPABILITIES_DEADLINE,
        ),
    )
}

/// The `helper`'s `answer` to `capabilities`: a success that prints
/// `expected`; the start's own failure (a deadline passed) stays itself.
fn capabilities(
    which: Helper,
    helper: &Path,
    expected: &str,
    answer: Result<std::process::Output>,
) -> Result<()> {
    let output = answer?;
    if !output.status.success() || String::from_utf8(output.stdout)?.trim() != expected {
        let refusal = match which {
            Helper::Prepared => "prepared helper has an incompatible runtime contract",
            Helper::Installed => "installed helper failed non-hardware capabilities verification",
        };
        return Err(format!("{refusal}: {}", helper.display()).into());
    }
    Ok(())
}

fn validate_existing_bundle(parent: Parent, directory: &Path, expected: &Bundle) -> Result<()> {
    let actual: Bundle = serde_json::from_slice(&fs::read(directory.join("bundle.json"))?)?;
    if &actual != expected {
        return Err(format!("existing bundle identity mismatch: {}", directory.display()).into());
    }
    for artifact in &actual.artifacts {
        let path = directory.join("artifacts").join(&artifact.file_name);
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.file_type().is_file()
            || metadata.len() != artifact.size_bytes
            || metadata.permissions().mode() & 0o777 != artifact.mode
            || oer_tools_os_durable::sha256_file(&oer_tools_os_durable::Host, &path)?
                != artifact.sha256
        {
            return Err(format!("existing bundle artifact mismatch: {}", path.display()).into());
        }
    }
    validate_prepared_contract(
        parent,
        actual.provider,
        &directory.join("artifacts"),
        &actual.artifacts,
    )?;
    Ok(())
}

fn source_identity(parent: Parent, root: &Path) -> Result<SourceIdentity> {
    let commit = oer_tools_repository_checkout::git::text(parent, root, ["rev-parse", "HEAD"])?;
    let state = oer_tools_repository_checkout::git::output(
        parent,
        root,
        ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .map_err(|error| format!("cannot capture repository state for fixture bundle: {error}"))?;
    let diff = oer_tools_repository_checkout::git::output(
        parent,
        root,
        ["diff", "--binary", "--no-ext-diff", "HEAD", "--"],
    )
    .map_err(|error| {
        format!("cannot capture repository content identity for fixture bundle: {error}")
    })?;
    let mut workspace = Sha256::new();
    workspace.update(&state);
    workspace.update(&diff);
    Ok(SourceIdentity {
        commit,
        dirty: !state.is_empty(),
        workspace_state_sha256: format!("{:x}", workspace.finalize()),
    })
}

fn bundle_identity(bundle: &Bundle) -> Result<String> {
    let mut identity = bundle.clone();
    identity.generation.clear();
    Ok(oer_tools_os_durable::sha256_bytes(&serde_json::to_vec(
        &identity,
    )?))
}

/// Copy `source` to the new file `destination`: the bytes copied and
/// their digest.
fn copy_and_hash(source: &Path, destination: &Path) -> Result<(u64, String)> {
    let mut source = File::open(source)?;
    let mut destination = File::create(destination)?;
    let mut digest = Sha256::new();
    let mut size = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        destination.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
        // OVERFLOW: a file's size fits a u64; a sum past it saturates and
        // then differs from the planned size, which refuses the bundle.
        size = size.saturating_add(count as u64);
    }
    Ok((size, format!("{:x}", digest.finalize())))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let mut file = File::create(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    Ok(())
}

pub(crate) fn validate_operator(operator: &str) -> Result<()> {
    if operator.is_empty()
        || operator == "root"
        || !operator
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err("operator must be a non-root Linux account name".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_answers_its_contract_by_a_success_that_prints_it() {
        use std::os::unix::process::ExitStatusExt as _;

        let answer = |code: i32, stdout: &[u8]| -> Result<std::process::Output> {
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(code << 8),
                stdout: stdout.to_vec(),
                stderr: Vec::new(),
            })
        };
        let helper = Path::new("/prepared/open-radio-net");
        for which in [Helper::Prepared, Helper::Installed] {
            assert!(capabilities(which, helper, "schema=1", answer(0, b"schema=1\n")).is_ok());
            for (code, stdout) in [(1, &b"schema=1\n"[..]), (0, b"schema=2\n"), (0, b"\xff")] {
                assert!(
                    capabilities(which, helper, "schema=1", answer(code, stdout)).is_err(),
                    "{which:?} {code} {stdout:?}"
                );
            }
        }
        let refused =
            capabilities(Helper::Prepared, helper, "schema=1", answer(1, b"")).unwrap_err();
        assert!(
            refused.to_string()
                == "prepared helper has an incompatible runtime contract: /prepared/open-radio-net",
            "{refused}"
        );
        let installed =
            Path::new("/var/lib/open-radio/fixture/linux-net/generations/g/open-radio-net");
        let refused = capabilities(
            Helper::Installed,
            installed,
            "schema=1",
            answer(0, b"schema=2\n"),
        )
        .unwrap_err();
        assert!(
            refused.to_string()
                == format!(
                    "installed helper failed non-hardware capabilities verification: {}",
                    installed.display()
                ),
            "{refused}"
        );
        // A start that passed its deadline is refused as itself.
        let late = capabilities(
            Helper::Installed,
            helper,
            "schema=1",
            Err(oer_tools_os_process::owned::DeadlineExceeded.into()),
        )
        .unwrap_err();
        assert!(
            late.is::<oer_tools_os_process::owned::DeadlineExceeded>(),
            "{late}"
        );
    }
}
