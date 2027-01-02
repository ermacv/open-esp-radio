//! Our `hostapd`, of the recipe in `lab/linux-net/hostapd`; never owns a
//! radio. It is built in the checkout's `target/hil/hostapd` and stands beside
//! the runs of the LAB service, which starts it without a checkout.
#![forbid(unsafe_code)]

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
use oer_host_os_process as process;
use oer_host_os_process::{Parent, Program};
use std::{
    fs,
    path::{Path, PathBuf},
};

const URL: &str = "https://w1.fi/releases/hostapd-2.12.tar.gz";
const SOURCE_SHA256: &str = "f43502561c28ba47ab77e18e1a973d07361c68cc8b14178e619bd5796b70eabd";

/// OpenWrt's patch and ours on top of it, in their order.
const PATCHES: [&str; 2] = ["300-noscan.patch", "310-ht40-unscanned.patch"];

/// Where the program stands for the service.
///
/// # Errors
/// The environment names no home.
pub fn installed() -> Result<PathBuf> {
    oer_host_os_files::xdg::path(oer_host_os_files::xdg::Base::Data, "hostapd/hostapd")
}

fn verify_source(bytes: &[u8]) -> Result<()> {
    if oer_host_os_files::sha256_bytes(bytes) != SOURCE_SHA256 {
        return Err("hostapd archive SHA-256 mismatch".into());
    }
    Ok(())
}

fn command(root: &Path, program: impl AsRef<std::ffi::OsStr>) -> Program {
    let mut command = Program::new(program);
    command.current_dir(root);
    command
}

/// Have hostapd of this checkout's recipe where [`installed`] names it; every program of the build starts under
/// `parent`. Nothing is done where the one that stands there is of the same inputs. A new one takes its place by a
/// rename, so a service that starts it meanwhile has the old one or the new one whole.
pub fn build(parent: Parent, root: &Path) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Err("the hostapd fixture build requires Linux".into());
    }
    let output = root.join("target/hil/hostapd");
    fs::create_dir_all(&output)?;
    let binary = installed()?;
    let place = binary.parent().ok_or("the program has no directory")?;
    fs::create_dir_all(place)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(place.join("build.lock"))?;
    // Another checkout's client may build its own now.
    lock.lock()?;
    let recipe = root.join("lab/linux-net/hostapd");
    let patches = PATCHES
        .iter()
        .map(|patch| {
            Ok(oer_host_os_files::sha256_bytes(&fs::read(
                recipe.join(patch),
            )?))
        })
        .collect::<Result<Vec<_>>>()?;
    let config = fs::read(recipe.join("build.config"))?;
    let compiler = tool_version(parent, command(root, "cc").arg("--version"))?;
    let libraries = tool_version(
        parent,
        command(root, "pkg-config").args([
            "--modversion",
            "libnl-3.0",
            "libnl-genl-3.0",
            "openssl",
        ]),
    )?;
    let inputs = serde_json::json!({"source":URL,"source_sha256":SOURCE_SHA256,
        "patches_sha256":patches,"config_sha256":oer_host_os_files::sha256_bytes(&config),"builder_sha256":oer_host_os_files::sha256_bytes(include_bytes!("hostapd.rs")),
        "compiler":compiler,"libraries":libraries});
    let provenance = place.join("provenance.json");
    if let (Ok(old), Ok(bytes)) = (fs::read(&provenance), fs::read(&binary))
        && let Ok(old) = serde_json::from_slice::<serde_json::Value>(&old)
        && old.get("inputs") == Some(&inputs)
        && old.get("binary_sha256").and_then(serde_json::Value::as_str)
            == Some(oer_host_os_files::sha256_bytes(&bytes).as_str())
    {
        return Ok(());
    }
    // The archive is a cache, verified on use: one absent, or cut short by
    // an earlier run, is downloaded again.
    let archive = output.join("hostapd-2.12.tar.gz");
    if fs::read(&archive).map_or(true, |bytes| verify_source(&bytes).is_err()) {
        process::run(
            parent,
            command(root, "curl")
                .args([
                    "--fail",
                    "--location",
                    "--silent",
                    "--show-error",
                    "--max-time",
                    "120",
                    "--output",
                ])
                .arg(&archive)
                .arg(URL),
        )?;
        verify_source(&fs::read(&archive)?)?;
    }
    let work = tempfile::tempdir_in(&output)?;
    process::run(
        parent,
        command(root, "tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(work.path()),
    )?;
    let source = work.path().join("hostapd-2.12");
    for patch in PATCHES {
        process::run(
            parent,
            command(root, "patch")
                .current_dir(&source)
                .args(["--batch", "--fuzz=0", "-p1", "-i"])
                .arg(recipe.join(patch)),
        )?;
    }
    fs::write(source.join("hostapd/.config"), config)?;
    process::run(
        parent,
        command(root, "make")
            .current_dir(source.join("hostapd"))
            .env_remove("MAKEFLAGS")
            .env_remove("MFLAGS")
            .env_remove("CFLAGS")
            .env_remove("CPPFLAGS")
            .env_remove("LDFLAGS")
            .arg(format!("-j{}", std::thread::available_parallelism()?.get()))
            .args(["CC=cc", "hostapd"]),
    )?;
    let built = source.join("hostapd/hostapd");
    verify_policy(parent, root, &built, work.path())?;
    // The provenance last: until it is there the one before names another binary, and the next run builds again.
    let beside = place.join("hostapd.new");
    fs::copy(&built, &beside)?;
    let hash = oer_host_os_files::sha256_bytes(&fs::read(&beside)?);
    fs::rename(&beside, &binary)?;
    let record = serde_json::json!({"inputs":inputs,"binary_sha256":hash});
    let beside = place.join("provenance.new");
    fs::write(&beside, serde_json::to_vec_pretty(&record)?)?;
    fs::rename(&beside, &provenance)?;
    eprintln!(
        "hostapd built and policy parser verified: {}",
        binary.display()
    );
    Ok(())
}

fn verify_policy(parent: Parent, root: &Path, binary: &Path, directory: &Path) -> Result<()> {
    let config = directory.join("parser.conf");
    // An intentional final syntax error prevents all driver initialization.
    fs::write(
        &config,
        "noscan=1\nht_coex=1\nobss_interval=30\noer_ht40_unscanned=1\nwpa_key_mgmt=SAE\n\
         rsn_override_key_mgmt=SAE\noer_parser_stop=1\n",
    )?;
    let output = command(root, binary)
        .arg(&config)
        .supervised_output(parent)?;
    let diagnostic = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if output.status.success()
        || !diagnostic.contains("unknown configuration item 'oer_parser_stop'")
        || !diagnostic.contains("1 errors found")
    {
        return Err(format!("hostapd policy parser verification failed: {diagnostic}").into());
    }
    Ok(())
}

fn tool_version(parent: Parent, command: &mut Program) -> Result<String> {
    let output = process::output(parent, command, std::time::Duration::from_secs(10))?;
    if !output.status.success() {
        return Err(format!(
            "hostapd build prerequisite failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_corrupt_source_before_extraction() {
        assert!(super::verify_source(b"not the pinned release").is_err());
    }
}
