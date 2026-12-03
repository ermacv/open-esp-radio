//! The Espressif USB Serial/JTAG boards attached to this host, from sysfs:
//! each one's USB location, its serial number (the chip's MAC) and its tty.

use std::path::{Path, PathBuf};

use crate::host::{self, Unreadable};

/// Espressif's USB vendor id and the USB Serial/JTAG's product id.
pub const VENDOR: &str = "303a";
pub const PRODUCT: &str = "1001";

/// One attached board.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attached {
    /// Its USB location, such as `3-8.3.4.4` ([`crate::hub::parent`]
    /// names its hub and port).
    pub location: String,
    pub mac: String,
    /// `/dev/ttyACM…`, once the kernel bound its CDC interface.
    pub tty: Option<PathBuf>,
}

/// The boards below the sysfs USB device directory `devices`
/// (`/sys/bus/usb/devices`), in location order, or what could not be read.
/// A node without an Espressif USB Serial/JTAG's ids or a serial number is
/// not a board; one that cannot be read refuses the whole answer.
pub fn attached_in(devices: &Path) -> Result<Vec<Attached>, Unreadable> {
    let mut boards = Vec::new();
    // It exists on every host with USB.
    for entry in host::entries(devices)? {
        let device = entry.path();
        let location = entry.file_name().to_string_lossy().into_owned();
        // An interface node (`3-8:1.0`) carries no ids; a device node that
        // left since the listing has none either.
        if location.contains(':')
            || host::text_if_present(&device.join("idVendor"))?.as_deref() != Some(VENDOR)
            || host::text_if_present(&device.join("idProduct"))?.as_deref() != Some(PRODUCT)
        {
            continue;
        }
        // A board is named by its MAC: a port without a serial number is no
        // board of the stand.
        let Some(mac) = host::text_if_present(&device.join("serial"))? else {
            continue;
        };
        boards.push(Attached {
            tty: tty_of(&device, &location)?,
            location,
            mac,
        });
    }
    boards.sort_by(|a, b| a.location.cmp(&b.location));
    Ok(boards)
}

/// The boards attached to this host.
pub fn attached() -> Result<Vec<Attached>, Unreadable> {
    attached_in(Path::new(crate::hub::SYSFS_USB_DEVICES))
}

/// The board whose MAC is `mac` below the sysfs USB device directory
/// `devices`: absent when it is not attached.
pub fn find_in(devices: &Path, mac: &str) -> Result<Option<Attached>, Unreadable> {
    Ok(attached_in(devices)?
        .into_iter()
        .find(|board| board.mac.eq_ignore_ascii_case(mac)))
}

/// The tty of the device's CDC-ACM interfaces: absent until the kernel
/// bound one (an interface without a `tty` directory), or when the device
/// left since it was listed.
fn tty_of(device: &Path, location: &str) -> Result<Option<PathBuf>, Unreadable> {
    let Some(interfaces) = host::entries_if_present(device)? else {
        return Ok(None);
    };
    let prefix = format!("{location}:");
    let mut ttys = Vec::new();
    for interface in interfaces {
        if !interface.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }
        if let Some(bound) = host::entries_if_present(&interface.path().join("tty"))? {
            ttys.extend(
                bound
                    .into_iter()
                    .map(|tty| Path::new("/dev").join(tty.file_name())),
            );
        }
    }
    ttys.sort();
    Ok(ttys.into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(root: &Path, location: &str, ids: (&str, &str), serial: &str, tty: Option<&str>) {
        let device = root.join(location);
        std::fs::create_dir_all(&device).unwrap();
        std::fs::write(device.join("idVendor"), format!("{}\n", ids.0)).unwrap();
        std::fs::write(device.join("idProduct"), format!("{}\n", ids.1)).unwrap();
        std::fs::write(device.join("serial"), format!("{serial}\n")).unwrap();
        if let Some(tty) = tty {
            std::fs::create_dir_all(device.join(format!("{location}:1.0/tty/{tty}"))).unwrap();
        }
    }

    #[test]
    fn finds_usb_serial_jtag_boards_with_their_tty() {
        let root = tempfile::tempdir().unwrap();
        device(
            root.path(),
            "3-8.3.4.4",
            (VENDOR, PRODUCT),
            "02:00:00:00:01:D0",
            Some("ttyACM1"),
        );
        device(
            root.path(),
            "3-8.3.2",
            (VENDOR, PRODUCT),
            "02:00:00:00:02:64",
            None,
        );
        device(root.path(), "3-8.3", ("0bda", "5411"), "hub", None);
        std::fs::create_dir_all(root.path().join("3-8.3.2:1.0")).unwrap();
        let boards = attached_in(root.path()).unwrap();
        assert_eq!(boards.len(), 2);
        assert_eq!(boards[0].location, "3-8.3.2");
        assert_eq!(boards[0].tty, None);
        assert_eq!(boards[1].mac, "02:00:00:00:01:D0");
        assert_eq!(boards[1].tty.as_deref(), Some(Path::new("/dev/ttyACM1")));
    }

    /// The failure of `result`'s read, which must be one.
    fn unread<T: std::fmt::Debug>(result: Result<T, Unreadable>) -> PathBuf {
        match result {
            Err(Unreadable::Path { path, .. }) => path,
            other => panic!("not an unreadable path: {other:?}"),
        }
    }

    /// One board `3-8.3.4.4` with its tty bound.
    fn one_board() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        device(
            root.path(),
            "3-8.3.4.4",
            (VENDOR, PRODUCT),
            "02:00:00:00:01:D0",
            Some("ttyACM1"),
        );
        root
    }

    #[test]
    fn a_sysfs_that_cannot_be_read_is_no_board_attached() {
        // The device directory: absent or not a directory.
        let root = one_board();
        let absent = root.path().join("absent");
        assert_eq!(unread(attached_in(&absent)), absent);
        assert_eq!(unread(find_in(&absent, "02:00:00:00:01:D0")), absent);
        let file = root.path().join("3-8.3.4.4/idVendor");
        assert_eq!(unread(attached_in(&file)), file);
        // A board's ids, its serial number and its interface's tty.
        for path in [
            "3-8.3.4.4/idVendor",
            "3-8.3.4.4/idProduct",
            "3-8.3.4.4/serial",
            "3-8.3.4.4/3-8.3.4.4:1.0/tty",
        ] {
            let root = one_board();
            let path = root.path().join(path);
            std::fs::remove_dir_all(&path)
                .or_else(|_| std::fs::remove_file(&path))
                .unwrap();
            // A directory where a file is read, a file where a directory is.
            if path.ends_with("tty") {
                std::fs::write(&path, "").unwrap();
            } else {
                std::fs::create_dir(&path).unwrap();
            }
            assert_eq!(unread(attached_in(root.path())), path);
            assert_eq!(unread(find_in(root.path(), "02:00:00:00:01:D0")), path);
        }
        // The device node itself, where its interfaces are listed.
        let root = one_board();
        let file = root.path().join("3-8.3.4.4/idVendor");
        assert_eq!(unread(tty_of(&file, "3-8.3.4.4")), file);
    }

    #[test]
    fn what_a_device_does_not_carry_is_an_answer() {
        // No ids, no serial number: no board; no tty yet: a board without.
        for (path, boards) in [
            ("3-8.3.4.4/idVendor", 0),
            ("3-8.3.4.4/serial", 0),
            ("3-8.3.4.4/3-8.3.4.4:1.0/tty", 1),
        ] {
            let root = one_board();
            let path = root.path().join(path);
            std::fs::remove_dir_all(&path)
                .or_else(|_| std::fs::remove_file(&path))
                .unwrap();
            let found = attached_in(root.path()).unwrap();
            assert_eq!(found.len(), boards, "{path:?}");
            assert!(found.iter().all(|board| board.tty.is_none()));
        }
        // A device that left once listed has no tty.
        let root = one_board();
        assert_eq!(
            tty_of(&root.path().join("3-8.3.4.5"), "3-8.3.4.5").unwrap(),
            None
        );
        assert_eq!(find_in(root.path(), "AA:AA:AA:AA:AA:AA"), Ok(None));
    }
}
