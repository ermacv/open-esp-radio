//! The pinned BusyBox with its `udhcpc` applet alone, built without root or
//! radio access. It is built in the checkout's `target/hil/udhcpc` and stands
//! beside the runs of the LAB service, which starts it without a checkout.
use oer_host_os_process::{self as process, Parent, Program, Stream};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::Result;

// SOURCE: Buildroot's upstream-derived busybox.hash, BusyBox 1.38.0.
// https://raw.githubusercontent.com/buildroot/buildroot/master/package/busybox/busybox.hash
const SHA256: &str = "34f9ea6ff8636f2c9241153b9114eefa9e65674a45318ae1ef95bb5f31c53bb2";
const URL: &str = "https://sources.buildroot.net/busybox/busybox-1.38.0.tar.bz2";

/// Where the program stands for the service.
///
/// # Errors
/// The environment names no home.
pub fn installed() -> Result<PathBuf> {
    oer_host_os_files::xdg::path(oer_host_os_files::xdg::Base::Data, "udhcpc/busybox")
}

fn command(root: &Path, program: &str) -> Program {
    let mut c = Program::new(program);
    c.current_dir(root);
    c
}

pub fn verify(bytes: &[u8]) -> Result<()> {
    if oer_host_os_files::sha256_bytes(bytes) != SHA256 {
        return Err("BusyBox archive SHA-256 mismatch".into());
    }
    Ok(())
}

/// Have the applet where [`installed`] names it; every program of the build starts under `parent`. Nothing is done where
/// the one that stands there is of the same inputs. A new one takes its place by a rename.
pub fn build(parent: Parent, root: &Path) -> Result<()> {
    let out = root.join("target/hil/udhcpc");
    fs::create_dir_all(&out)?;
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
    let seed = fs::read(root.join("lab/linux-net/udhcpc.config"))?;
    let compiler = process::output(
        parent,
        command(root, "cc").arg("--version"),
        std::time::Duration::from_secs(10),
    )?;
    if !compiler.status.success() {
        return Err("cannot inspect udhcpc compiler".into());
    }
    let inputs = serde_json::json!({"source":URL,"source_sha256":SHA256,"version":"1.38.0","config":std::str::from_utf8(&seed)?,"compiler":String::from_utf8(compiler.stdout)?,"builder_sha256":oer_host_os_files::sha256_bytes(include_bytes!("udhcpc.rs"))});
    let record = place.join("provenance.json");
    if let (Ok(bytes), Ok(old)) = (fs::read(&binary), fs::read(&record))
        && let Ok(old) = serde_json::from_slice::<serde_json::Value>(&old)
        && old.get("inputs") == Some(&inputs)
        && old.get("binary_sha256").and_then(serde_json::Value::as_str)
            == Some(oer_host_os_files::sha256_bytes(&bytes).as_str())
    {
        return Ok(());
    }
    // The archive is a cache, verified on use: one absent, or cut short by
    // an earlier run, is downloaded again.
    let archive = out.join("busybox-1.38.0.tar.bz2");
    if fs::read(&archive).map_or(true, |bytes| verify(&bytes).is_err()) {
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
        verify(&fs::read(&archive)?)?;
    }
    let work = tempfile::tempdir_in(&out)?;
    process::run(
        parent,
        command(root, "tar")
            .arg("-xjf")
            .arg(&archive)
            .arg("-C")
            .arg(work.path()),
    )?;
    let source = work.path().join("busybox-1.38.0");
    let config = work.path().join("seed.config");
    fs::write(&config, seed)?;
    let make = || {
        let mut c = command(&source, "make");
        c.env_remove("MAKEFLAGS")
            .env_remove("MFLAGS")
            .env_remove("CFLAGS")
            .env_remove("CPPFLAGS")
            .env_remove("LDFLAGS")
            .env_remove("CROSS_COMPILE")
            .stdin(Stream::null());
        c
    };
    process::run(parent, make().arg("allnoconfig"))?;
    let allno = fs::read_to_string(source.join(".config"))?;
    let configured = with_seed(&allno, std::str::from_utf8(&fs::read(&config)?)?);
    fs::write(source.join(".config"), configured)?;
    process::run(parent, make().arg("oldconfig"))?;
    process::run(
        parent,
        make()
            .arg(format!("-j{}", std::thread::available_parallelism()?.get()))
            .args(["CC=cc", "busybox"]),
    )?;
    // Single-applet BusyBox treats its first argument as the applet name;
    // --list is not an inspection command in that build. Inspect the actual
    // compiler-generated dispatch table without executing DHCP at build time.
    let table = fs::read_to_string(source.join("include/applet_tables.h"))?;
    if !only_udhcpc(&table) {
        return Err("DHCP build must contain only udhcpc".into());
    }
    let bytes = fs::read(source.join("busybox"))?;
    let provenance = serde_json::json!({"inputs":inputs,"binary_sha256":oer_host_os_files::sha256_bytes(&bytes),"applets":["udhcpc"]});
    // Each whole before it takes its place, the provenance last: a build cut
    // between them is done again.
    use std::os::unix::fs::PermissionsExt as _;
    let new = place.join("busybox.new");
    fs::write(&new, &bytes)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    fs::rename(&new, &binary)?;
    let new = place.join("provenance.new");
    fs::write(&new, serde_json::to_vec_pretty(&provenance)?)?;
    fs::rename(&new, record)?;
    eprintln!("udhcpc built and applet set verified");
    Ok(())
}

fn only_udhcpc(table: &str) -> bool {
    [
        "#define NUM_APPLETS 1",
        "#define SINGLE_APPLET_STR \"udhcpc\"",
        "#define SINGLE_APPLET_MAIN udhcpc_main",
    ]
    .into_iter()
    .all(|line| table.lines().any(|l| l == line))
}

fn with_seed(allno: &str, seed: &str) -> String {
    let keys = seed
        .lines()
        .filter_map(|s| s.split_once('=').map(|(key, _)| key))
        .collect::<Vec<_>>();
    let mut result = allno
        .lines()
        .filter(|line| {
            !keys.contains(&line.split('=').next().unwrap_or(""))
                && !line
                    .strip_prefix("# ")
                    .and_then(|s| s.split_whitespace().next())
                    .is_some_and(|key| keys.contains(&key))
        })
        .map(|s| format!("{s}\n"))
        .collect::<String>();
    result.push_str(seed);
    result.push('\n');
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn corrupt_sources_are_rejected_before_extraction() {
        assert!(super::verify(b"wrong archive").is_err());
    }
    #[test]
    fn applet_verification_never_executes_the_dhcp_client() {
        let good = "#define NUM_APPLETS 1\n#define SINGLE_APPLET_STR \"udhcpc\"\n#define SINGLE_APPLET_MAIN udhcpc_main\n";
        assert!(super::only_udhcpc(good));
        assert!(!super::only_udhcpc(
            &good.replace("NUM_APPLETS 1", "NUM_APPLETS 2")
        ));
        assert!(!super::only_udhcpc(&good.replace("\"udhcpc\"", "\"sh\"")));
    }
}
