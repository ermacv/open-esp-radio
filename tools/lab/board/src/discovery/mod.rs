//! The USB serial ports attached to the host, and a board's port by its
//! MAC: the `/dev/serial/by-id` link udev names after the board, which
//! survives a power cycle that gives it another `/dev/ttyACM*`.

pub use oer_tools_lab_model::device_id::DeviceId;

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use oer_tools_os_durable::{FileSystem, Host};
use serde::Serialize;

use crate::host::{self, Unreadable};

/// Where udev names serial ports by their device.
pub const BY_ID: &str = "/dev/serial/by-id";

/// A USB serial port attached now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AttachedPort {
    pub port: String,
    /// Its USB serial number as a board id, when it reports one that is a
    /// MAC.
    pub mac: Option<DeviceId>,
    pub vid: u16,
    pub pid: u16,
    pub product: Option<String>,
}

/// The USB serial ports attached to the host, or why they could not be
/// enumerated.
pub fn attached() -> Result<Vec<AttachedPort>, Unreadable> {
    Ok(serialport::available_ports()
        .map_err(|error| Unreadable::Ports(error.to_string()))?
        .into_iter()
        .filter_map(|port| match port.port_type {
            serialport::SerialPortType::UsbPort(usb) => Some(AttachedPort {
                port: port.port_name,
                mac: usb
                    .serial_number
                    .and_then(|serial| DeviceId::parse(&serial).ok()),
                vid: usb.vid,
                pid: usb.pid,
                product: usb.product,
            }),
            _ => None,
        })
        .collect())
}

/// Whether the board with `mac` is attached now.
pub fn is_attached(mac: &DeviceId) -> Result<bool, Unreadable> {
    Ok(attached()?
        .iter()
        .any(|port| port.mac.as_ref() == Some(mac)))
}

/// The port of the attached board with `mac`, absent when it is not
/// attached.
pub fn port_of(mac: &DeviceId) -> Result<Option<PathBuf>, Unreadable> {
    attached()?
        .into_iter()
        .find(|port| port.mac.as_ref() == Some(mac))
        .map(|port| named(&port.port, mac))
        .transpose()
}

/// The name a board with `mac`, enumerated at `port`, is reached by: its
/// `/dev/serial/by-id` link, else, where udev made no such link, `port`.
pub(crate) fn named(port: &str, mac: &DeviceId) -> Result<PathBuf, Unreadable> {
    Ok(by_id(&Host, Path::new(BY_ID), mac)?.unwrap_or_else(|| PathBuf::from(port)))
}

/// The port of the board with `mac` once it is attached, polling for
/// `within`: a reset or a power cycle can make its port re-enumerate.
/// Absent when it did not attach within `within`; an enumeration that
/// failed, or a cancellation, is the error.
pub fn wait_for(mac: &DeviceId, within: Duration) -> crate::Result<Option<PathBuf>> {
    let started = Instant::now();
    loop {
        if let Some(port) = port_of(mac)? {
            return Ok(Some(port));
        }
        if started.elapsed() >= within {
            return Ok(None);
        }
        oer_tools_os_process::sleep(Duration::from_millis(250))?;
    }
}

/// The MAC of the board behind `path`, following symlinks such as
/// `/dev/serial/by-id`: absent when `path` does not exist or no attached
/// board with a MAC is behind it.
pub fn mac_of(path: &Path) -> Result<Option<DeviceId>, Unreadable> {
    mac_of_in(&Host, path)
}

/// [`mac_of`], `path` and the ports resolved in `fs`.
fn mac_of_in(fs: &dyn FileSystem, path: &Path) -> Result<Option<DeviceId>, Unreadable> {
    let Some(canonical) = host::present(path, fs.canonicalize(path))? else {
        return Ok(None);
    };
    for port in attached()? {
        let name = Path::new(&port.port);
        // A port that left since the enumeration is not it.
        if host::present(name, fs.canonicalize(name))?.as_ref() == Some(&canonical) {
            return Ok(port.mac);
        }
    }
    Ok(None)
}

/// The link in `directory` of `fs` that names the USB Serial/JTAG port of
/// the board with `mac`; absent when there is none, the directory included:
/// udev makes it with its first link.
fn by_id(fs: &dyn FileSystem, directory: &Path, mac: &str) -> Result<Option<PathBuf>, Unreadable> {
    let Some(entries) = host::entries_if_present(fs, directory)? else {
        return Ok(None);
    };
    let mut links = entries
        .into_iter()
        .map(|entry| directory.join(entry))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_uppercase().contains(mac))
        })
        .collect::<Vec<_>>();
    links.sort();
    Ok(links.into_iter().next())
}

#[cfg(test)]
mod tests {
    use oer_tools_os_durable::Memory;

    use super::*;

    #[test]
    fn a_board_s_port_is_its_by_id_link() {
        let fs = Memory::new();
        let directory = Path::new(BY_ID);
        for name in [
            "usb-Espressif_USB_JTAG_serial_debug_unit_02:00:00:00:F6:D0-if00",
            "usb-Espressif_USB_JTAG_serial_debug_unit_02:00:00:00:25:64-if02",
            "usb-Espressif_USB_JTAG_serial_debug_unit_02:00:00:00:25:64-if00",
        ] {
            fs.symlink(Path::new("../../ttyACM0"), &directory.join(name))
                .unwrap();
        }
        // Of two links naming the board, the first by name.
        assert_eq!(
            by_id(&fs, directory, "02:00:00:00:25:64"),
            Ok(Some(directory.join(
                "usb-Espressif_USB_JTAG_serial_debug_unit_02:00:00:00:25:64-if00"
            )))
        );
        assert_eq!(by_id(&fs, directory, "AA:AA:AA:AA:AA:AA"), Ok(None));
        assert_eq!(
            by_id(&fs, &directory.join("absent"), "02:00:00:00:25:64"),
            Ok(None)
        );
    }

    #[test]
    fn a_by_id_directory_that_cannot_be_read_is_no_missing_link() {
        let fs = Memory::new();
        let directory = Path::new(BY_ID);
        fs.put(directory, b"").unwrap();
        assert!(matches!(
            by_id(&fs, directory, "02:00:00:00:25:64"),
            Err(Unreadable::Path { path, .. }) if path == directory
        ));
    }

    #[test]
    fn a_port_path_that_cannot_be_resolved_is_no_missing_board() {
        let fs = Memory::new();
        // No such path: no board behind it, the ports not even asked.
        assert_eq!(mac_of_in(&fs, Path::new("/dev/ttyACM9")), Ok(None));
        let looping = Path::new("/dev/loop");
        fs.symlink(looping, looping).unwrap();
        assert!(matches!(
            mac_of_in(&fs, looping),
            Err(Unreadable::Path { path, .. }) if path == looping
        ));
    }
}
