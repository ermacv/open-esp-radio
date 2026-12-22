//! The Espressif USB Serial/JTAG boards attached to this host, from sysfs:
//! each one's USB location, its serial number (the chip's MAC) and its tty.

use std::path::{Path, PathBuf};

use oer_tools_os_durable::FileSystem;

use crate::host::{self, Unreadable};

/// The sysfs USB device directory of this host.
pub const SYSFS_USB_DEVICES: &str = "/sys/bus/usb/devices";

/// Espressif's USB vendor id and the USB Serial/JTAG's product id.
pub const VENDOR: &str = "303a";
pub const PRODUCT: &str = "1001";

/// One attached board.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attached {
    /// Its USB location, such as `3-8.3.4.4` (the hub it hangs on and that hub's
    /// port are read from it).
    pub location: String,
    pub mac: String,
    /// `/dev/ttyACM…`, once the kernel bound its CDC interface.
    pub tty: Option<PathBuf>,
}

/// The boards below the sysfs USB device directory `devices`
/// (`/sys/bus/usb/devices`) of `fs`, in location order, or what could not
/// be read. A node without an Espressif USB Serial/JTAG's ids or a serial
/// number is not a board; one that cannot be read refuses the whole answer.
pub fn attached_in(fs: &dyn FileSystem, devices: &Path) -> Result<Vec<Attached>, Unreadable> {
    let mut boards = Vec::new();
    // It exists on every host with USB.
    for name in host::entries(fs, devices)? {
        let device = devices.join(&name);
        let location = name.to_string_lossy().into_owned();
        // An interface node (`3-8:1.0`) carries no ids; a device node that
        // left since the listing has none either.
        if location.contains(':')
            || host::text_if_present(fs, &device.join("idVendor"))?.as_deref() != Some(VENDOR)
            || host::text_if_present(fs, &device.join("idProduct"))?.as_deref() != Some(PRODUCT)
        {
            continue;
        }
        // A board is named by its MAC: a port without a serial number is no
        // board.
        let Some(mac) = host::text_if_present(fs, &device.join("serial"))? else {
            continue;
        };
        boards.push(Attached {
            tty: tty_of(fs, &device, &location)?,
            location,
            mac,
        });
    }
    boards.sort_by(|a, b| a.location.cmp(&b.location));
    Ok(boards)
}

/// The boards attached to this host.
pub fn attached() -> Result<Vec<Attached>, Unreadable> {
    attached_in(&oer_tools_os_durable::Host, Path::new(SYSFS_USB_DEVICES))
}

/// The board whose MAC is `mac` below the sysfs USB device directory
/// `devices` of `fs`: absent when it is not attached.
pub fn find_in(
    fs: &dyn FileSystem,
    devices: &Path,
    mac: &str,
) -> Result<Option<Attached>, Unreadable> {
    Ok(attached_in(fs, devices)?
        .into_iter()
        .find(|board| board.mac.eq_ignore_ascii_case(mac)))
}

/// The tty of the device's CDC-ACM interfaces: absent until the kernel
/// bound one (an interface without a `tty` directory), or when the device
/// left since it was listed.
fn tty_of(
    fs: &dyn FileSystem,
    device: &Path,
    location: &str,
) -> Result<Option<PathBuf>, Unreadable> {
    let Some(interfaces) = host::entries_if_present(fs, device)? else {
        return Ok(None);
    };
    let prefix = format!("{location}:");
    let mut ttys = Vec::new();
    for interface in interfaces {
        if !interface.to_string_lossy().starts_with(&prefix) {
            continue;
        }
        if let Some(bound) = host::entries_if_present(fs, &device.join(&interface).join("tty"))? {
            ttys.extend(bound.into_iter().map(|tty| Path::new("/dev").join(tty)));
        }
    }
    ttys.sort();
    Ok(ttys.into_iter().next())
}

#[cfg(test)]
mod tests {
    use oer_tools_os_durable::Memory;

    use super::*;

    /// The sysfs USB device directory of the tests' trees.
    const DEVICES: &str = "/sys/bus/usb/devices";

    fn devices() -> &'static Path {
        Path::new(DEVICES)
    }

    /// What a test makes of one part of a board's node.
    #[derive(Clone, Copy)]
    enum Part {
        /// As a board has it.
        Kept,
        /// Not there; for the tty, its interface is there without one.
        Absent,
        /// The other kind: a directory where a file is read, a file where
        /// a directory is.
        Other,
    }

    /// The parts of a board's node, by their path below its location.
    const PARTS: [&str; 4] = ["idVendor", "idProduct", "serial", "{location}:1.0/tty"];

    fn device(
        fs: &Memory,
        location: &str,
        ids: (&str, &str),
        serial: &str,
        tty: Option<&str>,
        changed: Option<(&str, Part)>,
    ) {
        let device = devices().join(location);
        fs.put(&device.join("product"), b"").unwrap();
        let texts = [
            format!("{}\n", ids.0),
            format!("{}\n", ids.1),
            format!("{serial}\n"),
        ];
        for (part, text) in PARTS.iter().zip(texts.iter().map(Some).chain([None])) {
            let path = device.join(part.replace("{location}", location));
            let part = match changed {
                Some((name, part_changed)) if name == *part => part_changed,
                _ => Part::Kept,
            };
            match (part, text) {
                (Part::Absent, Some(_)) => {}
                // The interface is there, its driver not yet bound: no tty.
                (Part::Absent, None) => {
                    if let Some(interface) = path.parent() {
                        fs.create_dir(interface).unwrap();
                    }
                }
                (Part::Kept, Some(text)) => fs.put(&path, text.as_bytes()).unwrap(),
                (Part::Kept, None) => {
                    if let Some(tty) = tty {
                        fs.put(&path.join(tty).join("dev"), b"").unwrap();
                    }
                }
                (Part::Other, Some(_)) => fs.put(&path.join("entry"), b"").unwrap(),
                (Part::Other, None) => fs.put(&path, b"").unwrap(),
            }
        }
    }

    #[test]
    fn finds_usb_serial_jtag_boards_with_their_tty() {
        let fs = Memory::new();
        device(
            &fs,
            "3-8.3.4.4",
            (VENDOR, PRODUCT),
            "02:00:00:00:01:D0",
            Some("ttyACM1"),
            None,
        );
        device(
            &fs,
            "3-8.3.2",
            (VENDOR, PRODUCT),
            "02:00:00:00:02:64",
            None,
            None,
        );
        device(&fs, "3-8.3", ("0bda", "5411"), "hub", None, None);
        fs.create_dir(&devices().join("3-8.3.2:1.0")).unwrap();
        let boards = attached_in(&fs, devices()).unwrap();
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

    /// One board `3-8.3.4.4` with its tty bound, but for `changed`.
    fn one_board(changed: Option<(&str, Part)>) -> Memory {
        let fs = Memory::new();
        device(
            &fs,
            "3-8.3.4.4",
            (VENDOR, PRODUCT),
            "02:00:00:00:01:D0",
            Some("ttyACM1"),
            changed,
        );
        fs
    }

    #[test]
    fn a_sysfs_that_cannot_be_read_is_no_board_attached() {
        // The device directory: absent or not a directory.
        let fs = one_board(None);
        let absent = devices().join("absent");
        assert_eq!(unread(attached_in(&fs, &absent)), absent);
        assert_eq!(unread(find_in(&fs, &absent, "02:00:00:00:01:D0")), absent);
        let file = devices().join("3-8.3.4.4/idVendor");
        assert_eq!(unread(attached_in(&fs, &file)), file);
        // A board's ids, its serial number and its interface's tty: a
        // directory where a file is read, a file where a directory is.
        for part in PARTS {
            let fs = one_board(Some((part, Part::Other)));
            let path = devices()
                .join("3-8.3.4.4")
                .join(part.replace("{location}", "3-8.3.4.4"));
            assert_eq!(unread(attached_in(&fs, devices())), path);
            assert_eq!(unread(find_in(&fs, devices(), "02:00:00:00:01:D0")), path);
        }
        // The device node itself, where its interfaces are listed.
        assert_eq!(unread(tty_of(&fs, &file, "3-8.3.4.4")), file);
    }

    #[test]
    fn what_a_device_does_not_carry_is_an_answer() {
        // No ids, no serial number: no board; no tty yet: a board without.
        for (part, boards) in [("idVendor", 0), ("serial", 0), ("{location}:1.0/tty", 1)] {
            let fs = one_board(Some((part, Part::Absent)));
            let found = attached_in(&fs, devices()).unwrap();
            assert_eq!(found.len(), boards, "{part}");
            assert!(found.iter().all(|board| board.tty.is_none()));
        }
        // A device that left once listed has no tty.
        let fs = one_board(None);
        assert_eq!(
            tty_of(&fs, &devices().join("3-8.3.4.5"), "3-8.3.4.5").unwrap(),
            None
        );
        assert_eq!(find_in(&fs, devices(), "AA:AA:AA:AA:AA:AA"), Ok(None));
    }
}
