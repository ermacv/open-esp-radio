//! The one-time root setup of the `linux-net` helper
//! (`tools/lab/linux-net/README.md`): the launcher's capabilities, the
//! journal group and the operator's linger. Only scenarios where the host's
//! own adapter is the station use it: a stand file that declares the host's
//! station (`[local_station]`) needs it, and each missing part fails naming
//! the command that sets it up; any other stand notes what is not
//! available. The rights the helper's udev rules give (`/dev/rfkill`, the
//! boards' USB nodes) are the doctor's own checks.

use std::path::Path;

use oer_tools_lab_fixture::linux_net::{CAPABILITIES, LAUNCHER};

use super::{Check, Outcome, Result, check};
/// The groups whose members read the kernel's log in the journal
/// (journalctl(1), "--dmesg": the system journal is readable by
/// `systemd-journal`, `adm` and `wheel`).
const JOURNAL_READERS: [&str; 3] = ["systemd-journal", "adm", "wheel"];
/// Where logind records a user's linger (loginctl(1), `enable-linger`).
const LINGER: &str = "/var/lib/systemd/linger";

/// The checks of the helper's setup: failures when the stand declares the
/// host's station (`required`), notes otherwise.
pub(super) fn checks(required: bool) -> Vec<Check> {
    let user = operator();
    [
        check("linux-net launcher", launcher()),
        check(
            "journal group",
            std::fs::read_to_string("/etc/group")
                .map_err(Into::into)
                .and_then(|groups| journal_reader(&groups, &own_groups()?)),
        ),
        check(
            "linger",
            user.and_then(|user| lingers(&user, std::fs::exists(Path::new(LINGER).join(&user)))),
        ),
    ]
    .into_iter()
    .map(|found| unless_required(found, required))
    .collect()
}

/// A failure of the helper's setup as a note when the stand does not need
/// the helper.
fn unless_required(found: Check, required: bool) -> Check {
    match found.outcome {
        Outcome::Fail(failure) if !required => Check {
            name: found.name,
            outcome: Outcome::Note(format!(
                "scenarios with the host's own adapter are not available: {failure}"
            )),
        },
        outcome => Check {
            name: found.name,
            outcome,
        },
    }
}

/// The launcher holds its three capabilities permitted: the thin line of
/// its extended attribute.
fn launcher() -> Result<()> {
    let path = oer_tools_lab_fixture::linux_net::launcher_in(|name| std::env::var_os(name))?;
    capabilities(&path, read_capability(&path))
}

#[cfg(target_os = "linux")]
fn read_capability(path: &Path) -> std::io::Result<Vec<u8>> {
    // `struct vfs_ns_cap_data`, the largest form (linux/capability.h).
    let mut buffer = [0u8; 24];
    let length = rustix::fs::getxattr(path, "security.capability", &mut buffer[..])?;
    Ok(buffer.get(..length).unwrap_or_default().to_vec())
}

#[cfg(not(target_os = "linux"))]
fn read_capability(_path: &Path) -> std::io::Result<Vec<u8>> {
    Err(std::io::Error::other("file capabilities are Linux's"))
}

/// Whether `found`, the read of `path`'s `security.capability`, permits
/// [`CAPABILITIES`].
fn capabilities(path: &Path, found: std::io::Result<Vec<u8>>) -> Result<()> {
    let setcap = format!(
        "sudo setcap cap_net_admin,cap_net_raw,cap_net_bind_service+p {}",
        path.display()
    );
    let bytes = match found {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "{} is not installed; install -D -m 0700 /usr/bin/setpriv ~/{LAUNCHER}, then {setcap}",
                path.display()
            )
            .into());
        }
        Err(error) if error.raw_os_error() == Some(enodata()) => {
            return Err(format!("{} has no file capabilities; {setcap}", path.display()).into());
        }
        Err(error) => {
            return Err(format!("{} could not be read: {error}", path.display()).into());
        }
    };
    let permitted = permitted(&bytes).ok_or_else(|| {
        format!(
            "{} has an unknown capability record; {setcap}",
            path.display()
        )
    })?;
    if permitted & CAPABILITIES == CAPABILITIES {
        Ok(())
    } else {
        Err(format!("{} lacks a capability; {setcap}", path.display()).into())
    }
}

/// `ENODATA`: the file has no such attribute (getxattr(2)).
fn enodata() -> i32 {
    rustix::io::Errno::NODATA.raw_os_error()
}

/// The permitted set of a `vfs_cap_data` or `vfs_ns_cap_data` record
/// (linux/capability.h): its revision in the top byte of the first word,
/// then each 32-bit half's permitted and inheritable words.
fn permitted(bytes: &[u8]) -> Option<u64> {
    let word = |at: usize| {
        bytes
            .get(at..at.checked_add(4)?)
            .and_then(|word| <[u8; 4]>::try_from(word).ok())
            .map(u32::from_le_bytes)
    };
    let low = u64::from(word(4)?);
    let high = match (word(0)? & 0xff00_0000, bytes.len()) {
        // VFS_CAP_REVISION_2 (20 bytes) and VFS_CAP_REVISION_3 (24).
        (0x0200_0000, 20) | (0x0300_0000, 24) => u64::from(word(12)?),
        // VFS_CAP_REVISION_1 holds the low half alone (12 bytes).
        (0x0100_0000, 12) => 0,
        _ => return None,
    };
    Some(low | high << 32)
}

/// The process's groups: the thin line.
#[cfg(target_os = "linux")]
fn own_groups() -> Result<Vec<u32>> {
    let mut groups = rustix::process::getgroups()?
        .into_iter()
        .map(rustix::process::Gid::as_raw)
        .collect::<Vec<_>>();
    groups.push(rustix::process::getegid().as_raw());
    Ok(groups)
}

#[cfg(not(target_os = "linux"))]
fn own_groups() -> Result<Vec<u32>> {
    Err("groups are read on Linux".into())
}

/// Whether one of `groups` is a journal reader by `group_file`
/// (`/etc/group`'s lines `name:password:gid:members`).
fn journal_reader(group_file: &str, groups: &[u32]) -> Result<()> {
    let reads = group_file.lines().any(|line| {
        let mut fields = line.split(':');
        let name = fields.next();
        let gid = fields.nth(1).and_then(|gid| gid.parse::<u32>().ok());
        matches!((name, gid), (Some(name), Some(gid))
            if JOURNAL_READERS.contains(&name) && groups.contains(&gid))
    });
    if reads {
        Ok(())
    } else {
        Err(
            "the operator reads no kernel log; sudo usermod -aG systemd-journal \"$USER\", \
             then log in again"
                .into(),
        )
    }
}

/// The operator's name, from `/etc/passwd` by the effective user: the thin
/// line.
#[cfg(target_os = "linux")]
fn operator() -> Result<String> {
    let passwd = std::fs::read_to_string("/etc/passwd")?;
    user_name(&passwd, rustix::process::geteuid().as_raw())
        .map(str::to_owned)
        .ok_or_else(|| "the operator has no line in /etc/passwd".into())
}

#[cfg(not(target_os = "linux"))]
fn operator() -> Result<String> {
    Err("users are read on Linux".into())
}

/// The name of `uid` in `passwd` (`/etc/passwd`'s lines
/// `name:password:uid:…`).
fn user_name(passwd: &str, uid: u32) -> Option<&str> {
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        (fields.nth(1)?.parse::<u32>().ok()? == uid).then_some(name)
    })
}

/// Whether `user` lingers, by `exists`, the answer for its linger file.
fn lingers(user: &str, exists: std::io::Result<bool>) -> Result<()> {
    match exists {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "{user} does not linger, so $XDG_RUNTIME_DIR exists only while {user} is logged in; \
             sudo loginctl enable-linger {user}"
        )
        .into()),
        Err(error) => Err(format!("{LINGER}/{user} could not be read: {error}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_s_setup_fails_only_where_the_stand_declares_the_host_s_station() {
        let missing = || Check {
            name: "linux-net launcher",
            outcome: Outcome::Fail("~/x is not installed".to_owned()),
        };
        assert_eq!(unless_required(missing(), true).outcome, missing().outcome);
        assert_eq!(
            unless_required(missing(), false).outcome,
            Outcome::Note(
                "scenarios with the host's own adapter are not available: ~/x is not installed"
                    .to_owned()
            )
        );
        let present = Check {
            name: "linger",
            outcome: Outcome::Pass,
        };
        assert_eq!(unless_required(present, false).outcome, Outcome::Pass);
    }

    const LAUNCHER_PATH: &str = "/home/operator/.local/libexec/oer-net-caps";

    /// A `vfs_cap_data` record of revision 2 permitting `permitted`.
    fn record(permitted: u64) -> Vec<u8> {
        let mut bytes = 0x0200_0000_u32.to_le_bytes().to_vec();
        for word in [permitted as u32, 0, (permitted >> 32) as u32, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    fn launcher_check(found: std::io::Result<Vec<u8>>) -> std::result::Result<(), String> {
        capabilities(Path::new(LAUNCHER_PATH), found).map_err(|error| error.to_string())
    }

    #[test]
    fn the_launcher_permits_the_three_capabilities_or_names_setcap() {
        launcher_check(Ok(record(CAPABILITIES))).unwrap();
        launcher_check(Ok(record(CAPABILITIES | 1))).unwrap();
        let setcap =
            format!("sudo setcap cap_net_admin,cap_net_raw,cap_net_bind_service+p {LAUNCHER_PATH}");
        for (found, why) in [
            (Ok(record(CAPABILITIES & !(1 << 10))), "lacks a capability"),
            (
                Err(std::io::Error::from_raw_os_error(enodata())),
                "has no file capabilities",
            ),
            (Ok(vec![0; 7]), "unknown capability record"),
        ] {
            let error = launcher_check(found).unwrap_err();
            assert!(error.contains(why) && error.ends_with(&setcap), "{error}");
        }
        let missing = launcher_check(Err(std::io::ErrorKind::NotFound.into())).unwrap_err();
        assert!(
            missing.contains("install -D -m 0700 /usr/bin/setpriv") && missing.ends_with(&setcap),
            "{missing}"
        );
    }

    #[test]
    fn a_capability_record_of_each_revision_gives_its_permitted_set() {
        assert_eq!(
            permitted(&record(CAPABILITIES | 1 << 40)),
            Some(CAPABILITIES | 1 << 40)
        );
        let mut namespaced = record(CAPABILITIES | 1 << 33);
        namespaced[3] = 0x03;
        namespaced.extend_from_slice(&1000_u32.to_le_bytes());
        assert_eq!(permitted(&namespaced), Some(CAPABILITIES | 1 << 33));
        let first = [0x0100_0000_u32, 0x3400, 0]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(permitted(&first), Some(CAPABILITIES));
        assert_eq!(permitted(&record(CAPABILITIES)[..16]), None, "cut short");
    }

    #[test]
    fn a_member_of_a_journal_group_reads_the_kernel_log() {
        let groups =
            "root:x:0:\nwheel:x:998:operator\nsystemd-journal:x:190:\nuucp:x:987:operator\n";
        journal_reader(groups, &[1000, 998]).unwrap();
        journal_reader(groups, &[190]).unwrap();
        let error = journal_reader(groups, &[1000, 987])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("sudo usermod -aG systemd-journal"),
            "{error}"
        );
    }

    #[test]
    fn the_operator_lingers_or_is_named_for_loginctl() {
        let passwd =
            "root:x:0:0::/root:/bin/bash\noperator:x:1000:1000::/home/operator:/bin/bash\n";
        assert_eq!(user_name(passwd, 1000), Some("operator"));
        assert_eq!(user_name(passwd, 1001), None);
        lingers("operator", Ok(true)).unwrap();
        let error = lingers("operator", Ok(false)).unwrap_err().to_string();
        assert!(
            error.ends_with("sudo loginctl enable-linger operator"),
            "{error}"
        );
        let unread = lingers("operator", Err(std::io::Error::from_raw_os_error(13)))
            .unwrap_err()
            .to_string();
        assert!(unread.contains("could not be read"), "{unread}");
    }
}
