//! Whether the host is set up for the stand, by the rights the stand's user
//! has, not by the files that grant them (another rule may grant the same):
//! the stand file and the chip profiles of its boards under test, `uhubctl`
//! reaching every stand hub without sudo, `/dev/rfkill` and every attached
//! board's USB node open to this user for reading and writing,
//! NetworkManager leaving `wlan0` to the fixtures, and the one-time root
//! setup of the `linux-net` helper (`linux_net`), which only a stand that
//! declares the host's own station (`[local_station]`) requires.

use std::{path::Path, time::Duration};

mod linux_net;

use oer_tools_lab_model::Stand;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The radio switches' device, which the host's fixtures write.
const RFKILL: &str = "/dev/rfkill";

/// One check of the stand doctor.
#[derive(Debug, Eq, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub outcome: Outcome,
}

/// What a check found.
#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Pass,
    /// Not set up, and nothing in the stand file needs it: what is not
    /// available.
    Note(String),
    /// Not set up, and the stand needs it.
    Fail(String),
}

fn check(name: &'static str, result: Result<()>) -> Check {
    Check {
        name,
        outcome: match result {
            Ok(()) => Outcome::Pass,
            Err(error) => Outcome::Fail(error.to_string()),
        },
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
        "uhubctl without sudo",
        match &stand {
            Ok(stand) => uhubctl_reaches(stand),
            Err(_) => Err("needs the stand file's hubs".into()),
        },
    ));
    checks.push(check(
        "rfkill for writing",
        readable_and_writable(Path::new(RFKILL), access(Path::new(RFKILL))),
    ));
    checks.push(check(
        "boards' USB nodes",
        match &stand {
            Ok(stand) => board_nodes(stand, &serial_links()),
            Err(_) => Err("needs the stand file's boards".into()),
        },
    ));
    checks.push(check("wlan0 unmanaged", wlan0_unmanaged(parent)));
    let host_station = stand
        .as_ref()
        .is_ok_and(|stand| stand.local_station.is_some());
    checks.extend(linux_net::checks(host_station));
    checks
}

/// Whether this user may open `path` for reading and writing, from
/// `allowed`, its access(2) check: the right, not the rule that grants it.
/// Nothing is opened: opening a board's port moves its DTR and RTS, which
/// can reset a board another lease holds.
fn readable_and_writable(path: &Path, allowed: std::io::Result<()>) -> Result<()> {
    allowed.map_err(|error| {
        format!(
            "{} cannot be opened for reading and writing by this user: {error}",
            path.display()
        )
        .into()
    })
}

/// access(2) for reading and writing: the thin line.
fn access(path: &Path) -> std::io::Result<()> {
    rustix::fs::access(
        path,
        rustix::fs::Access::READ_OK | rustix::fs::Access::WRITE_OK,
    )
    .map_err(Into::into)
}

/// `/dev/serial/by-id`'s links: the thin line. No directory is no link.
fn serial_links() -> Vec<std::path::PathBuf> {
    std::fs::read_dir("/dev/serial/by-id")
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .collect()
        })
        .unwrap_or_default()
}

/// Every attached stand board's USB node, found among `links` by the MAC
/// its `/dev/serial/by-id` name carries, open to this user for reading and
/// writing. A board not attached is not checked.
fn board_nodes(stand: &Stand, links: &[std::path::PathBuf]) -> Result<()> {
    nodes_allowed(stand, links, access)
}

fn nodes_allowed(
    stand: &Stand,
    links: &[std::path::PathBuf],
    allowed: impl Fn(&Path) -> std::io::Result<()>,
) -> Result<()> {
    let refused = stand
        .boards
        .iter()
        .filter_map(|board| {
            let mac = board.mac.to_ascii_uppercase();
            let link = links.iter().find(|link| {
                link.file_name()
                    .is_some_and(|name| name.to_string_lossy().to_ascii_uppercase().contains(&mac))
            })?;
            let refused = allowed(link).err()?;
            Some(format!("{} ({}): {refused}", board.id, link.display()))
        })
        .collect::<Vec<_>>();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "not open to this user for reading and writing: {}",
            refused.join("; ")
        )
        .into())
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
    fn a_right_is_checked_by_access_and_its_refusal_named() {
        let path = Path::new("/dev/rfkill");
        readable_and_writable(path, Ok(())).unwrap();
        let refused = readable_and_writable(path, Err(std::io::Error::from_raw_os_error(13)))
            .unwrap_err()
            .to_string();
        assert!(
            refused.starts_with(
                "/dev/rfkill cannot be opened for reading and writing by this user: Permission denied"
            ),
            "{refused}"
        );
    }

    #[test]
    fn each_attached_board_s_node_is_found_by_its_mac_and_a_refused_one_named() {
        let stand = Stand::parse(
            "schema = 2\n[[board]]\nid = \"s31-a\"\nusb-serial = \"1C:29:04:D0:23:A6\"\n\
             chip = \"esp32s31\"\nroles = [\"dut\"]\n[[board]]\nid = \"away\"\n\
             usb-serial = \"02:00:00:00:00:01\"\nchip = \"esp32s31\"\nroles = [\"dut\"]\n",
        )
        .unwrap();
        let links = [
            std::path::PathBuf::from(
                "/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_1C:29:04:D0:23:A6-if00",
            ),
            std::path::PathBuf::from("/dev/serial/by-id/usb-other-if00"),
        ];
        // The board not attached is not checked; the attached one is.
        let asked = std::cell::RefCell::new(Vec::new());
        nodes_allowed(&stand, &links, |path| {
            asked.borrow_mut().push(path.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(*asked.borrow(), [links[0].clone()]);
        let refused = nodes_allowed(&stand, &links, |_| {
            Err(std::io::Error::from_raw_os_error(13))
        })
        .unwrap_err()
        .to_string();
        assert!(
            refused.contains("s31-a (/dev/serial/by-id/usb-Espressif"),
            "{refused}"
        );
        assert!(!refused.contains("away"), "{refused}");
    }
}
