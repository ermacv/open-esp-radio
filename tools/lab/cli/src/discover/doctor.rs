//! Whether the host is set up for the stand: the stand file and its chip
//! profiles, the repository's udev rule that lets the stand's user switch
//! hub ports, `uhubctl` reaching every stand hub without sudo,
//! NetworkManager leaving `wlan0` to the fixtures, and the one-time root
//! setup of the `linux-net` helper (`linux_net`).

use std::{path::Path, time::Duration};

mod linux_net;

use oer_tools_lab_model::Stand;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Where the repository's host files are installed.
const UDEV_RULE: &str = "/etc/udev/rules.d/52-oer-uhubctl.rules";
const NETWORKMANAGER_CONF: &str = "/etc/NetworkManager/conf.d/oer-unmanaged.conf";

/// One check of the stand doctor.
#[derive(Debug, Eq, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub failure: Option<String>,
}

fn check(name: &'static str, result: Result<()>) -> Check {
    Check {
        name,
        failure: result.err().map(|error| error.to_string()),
    }
}

/// Every check of the host of the repository at `root` with the stand file
/// at `path`; `nmcli` starts under `parent`.
pub fn doctor(parent: oer_tools_os_process::Parent, root: &Path, path: &Path) -> Vec<Check> {
    let stand = Stand::load(&oer_tools_os_durable::Host, path);
    let stand_check = match &stand {
        Ok(stand) => oer_tools_chip_profile::Profile::all(&oer_tools_os_durable::Host, root)
            .map_err(|error| error.to_string().into())
            .and_then(|chips| stand.validate_chips(&chips)),
        Err(error) => Err(error.to_string().into()),
    };
    let mut checks = vec![check("stand file", stand_check)];
    checks.push(check(
        "udev rule",
        same_file(
            &root.join("tools/lab/board/stand/udev/52-oer-uhubctl.rules"),
            Path::new(UDEV_RULE),
        )
        .map_err(|error| format!("{error}; install it with sudo and reload udev").into()),
    ));
    checks.push(check(
        "uhubctl without sudo",
        match &stand {
            Ok(stand) => uhubctl_reaches(stand),
            Err(_) => Err("needs the stand file's hubs".into()),
        },
    ));
    checks.push(check(
        "NetworkManager configuration",
        same_file(
            &root.join("tools/lab/router/stand/networkmanager/oer-unmanaged.conf"),
            Path::new(NETWORKMANAGER_CONF),
        )
        .map_err(|error| format!("{error}; install it with sudo and reload NetworkManager").into()),
    ));
    checks.push(check("wlan0 unmanaged", wlan0_unmanaged(parent)));
    checks.extend(linux_net::checks(root));
    checks
}

/// Whether `installed` holds the repository's `source`.
pub fn same_file(source: &Path, installed: &Path) -> Result<()> {
    let wanted = std::fs::read(source)?;
    compare(source, &wanted, installed, std::fs::read(installed))
}

/// Whether `found`, the read of `installed`, holds `wanted`, the content of
/// `source`: a file that is not there is not installed; one that could not
/// be read for another reason is that error, with its path.
fn compare(
    source: &Path,
    wanted: &[u8],
    installed: &Path,
    found: std::io::Result<Vec<u8>>,
) -> Result<()> {
    match found {
        Ok(found) if found == wanted => Ok(()),
        Ok(_) => Err(format!("{} differs from {}", installed.display(), source.display()).into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("{} is not installed", installed.display()).into())
        }
        Err(error) => Err(format!("{} could not be read: {error}", installed.display()).into()),
    }
}

/// `uhubctl` reads every stand hub without sudo.
fn uhubctl_reaches(stand: &Stand) -> Result<()> {
    let hubs = super::discovery::hubs()?;
    let unreached = stand
        .hubs
        .iter()
        .filter(|hub| !hubs.iter().any(|status| status.location == hub.usb2))
        .map(|hub| format!("{} ({})", hub.id, hub.usb2))
        .collect::<Vec<_>>();
    if unreached.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "uhubctl does not report {}: not attached, or not readable without sudo",
            unreached.join(", ")
        )
        .into())
    }
}

fn wlan0_unmanaged(parent: oer_tools_os_process::Parent) -> Result<()> {
    let output = oer_tools_os_process::output(
        parent,
        oer_tools_os_process::Program::new("nmcli").args(["-t", "-f", "DEVICE,STATE", "device"]),
        Duration::from_secs(10),
    )?;
    wlan0_state(&String::from_utf8_lossy(&output.stdout))
}

/// `wlan0`'s state in `nmcli -t -f DEVICE,STATE device`: it must be
/// unmanaged, or absent from NetworkManager.
pub fn wlan0_state(report: &str) -> Result<()> {
    match report
        .lines()
        .find_map(|line| line.strip_prefix("wlan0:"))
        .map(str::trim)
    {
        None | Some("unmanaged") => Ok(()),
        Some(state) => Err(format!("NetworkManager manages wlan0 ({state})").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wlan0_must_be_left_to_the_fixtures() {
        assert!(wlan0_state("wlan0:unmanaged\nlo:unmanaged\n").is_ok());
        assert!(wlan0_state("eth0:connected\n").is_ok(), "no wlan0 at all");
        let error = wlan0_state("wlan0:disconnected\n").unwrap_err().to_string();
        assert!(error.contains("manages wlan0 (disconnected)"), "{error}");
    }

    #[test]
    fn an_installed_host_file_matches_the_repository() {
        let source = Path::new("/repository/rule.conf");
        let installed = Path::new("/etc/rule.conf");
        let compare =
            |found| compare(source, b"rule\n", installed, found).map_err(|error| error.to_string());
        let missing = compare(Err(std::io::ErrorKind::NotFound.into())).unwrap_err();
        assert_eq!(missing, "/etc/rule.conf is not installed");
        // A file that could not be read is no missing file.
        let unread = compare(Err(std::io::Error::from_raw_os_error(13))).unwrap_err();
        assert!(
            unread.starts_with("/etc/rule.conf could not be read: Permission denied"),
            "{unread}"
        );
        let differs = compare(Ok(b"old rule\n".to_vec())).unwrap_err();
        assert_eq!(differs, "/etc/rule.conf differs from /repository/rule.conf");
        compare(Ok(b"rule\n".to_vec())).unwrap();
    }
}
