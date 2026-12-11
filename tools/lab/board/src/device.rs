//! The attached development boards and what a process does with one while
//! it holds its device lock: write an image bundle, start it, reset it and
//! read its console.
//!
//! A board is found by its USB serial number, the MAC of an Espressif USB
//! Serial/JTAG port. Its chip is not visible on USB; it is known once a
//! write or a probe connected to its ROM, which records it in the user's
//! cache (`devices/<MAC>.chip`).

use std::path::{Path, PathBuf};

use oer_tools_os_durable::FileSystem;
use serde::Serialize;

use crate::discovery as ports;

use oer_tools_lab_model::device_id::DeviceId;

/// An attached board.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Device {
    /// Its `/dev/serial/by-id` link, else the enumerated port.
    pub port: PathBuf,
    pub mac: DeviceId,
    /// Its chip id, once a write or a probe saw it.
    pub chip: Option<String>,
}

/// Every attached board with a MAC serial number, or what could not be
/// read: the ports, a board's by-id name or its chip record.
pub fn devices() -> crate::Result<Vec<Device>> {
    let mut devices = Vec::new();
    for port in ports::attached()? {
        let Some(mac) = port.mac else {
            continue;
        };
        devices.push(Device {
            port: ports::named(&port.port, &mac)?,
            chip: known_chip(&oer_tools_os_durable::Host, &mac)?,
            mac,
        });
    }
    Ok(devices)
}

/// The attached board `query` names: a MAC, a port path, or nothing when
/// exactly one board is attached.
pub fn find(query: Option<&str>) -> crate::Result<Device> {
    let devices = devices()?;
    let found = match query {
        None => match devices.as_slice() {
            [one] => Some(one.clone()),
            [] => return Err("no board is attached".into()),
            _ => {
                return Err(format!(
                    "{} boards are attached; name one with --device MAC|PORT: {}",
                    devices.len(),
                    devices
                        .iter()
                        .map(|device| device.mac.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
        },
        Some(query) => match DeviceId::parse(query) {
            Ok(mac) => devices.into_iter().find(|device| device.mac == mac),
            Err(_) => {
                let mac = ports::mac_of(Path::new(query))?;
                devices
                    .into_iter()
                    .find(|device| Some(&device.mac) == mac.as_ref())
            }
        },
    };
    found.ok_or_else(|| format!("no attached board is `{}`", query.unwrap_or_default()).into())
}

/// The chip a write or a probe last saw on the board with `mac`, its
/// record in the user's cache in `fs`: absent when none saw it (no record,
/// or an empty one). A record that could not be found or read is the
/// error: the ROM is not asked again on it.
pub fn known_chip(fs: &dyn FileSystem, mac: &DeviceId) -> crate::Result<Option<String>> {
    Ok(chip_in(fs, &chip_record(mac)?)?)
}

/// The chip the record at `record` of `fs` names, absent without one.
fn chip_in(fs: &dyn FileSystem, record: &Path) -> Result<Option<String>, crate::host::Unreadable> {
    Ok(crate::host::text_if_present(fs, record)?.filter(|chip| !chip.is_empty()))
}

fn chip_record(mac: &DeviceId) -> crate::Result<PathBuf> {
    Ok(
        oer_tools_os_durable::xdg::path(oer_tools_os_durable::xdg::Base::Cache, "devices")?
            .join(format!("{}.chip", mac.compact())),
    )
}

/// Record `chip` as the chip of the board with `mac`, in the user's cache
/// in `fs`.
pub fn remember_chip(fs: &dyn FileSystem, mac: &DeviceId, chip: &str) -> crate::Result<()> {
    remember_in(fs, &chip_record(mac)?, chip)
}

/// Write `chip` to the record at `record` of `fs` plainly, its directory
/// made where missing: a write cut short leaves a part of the name, which
/// the next write or probe of the board replaces.
fn remember_in(fs: &dyn FileSystem, record: &Path, chip: &str) -> crate::Result<()> {
    if let Some(directory) = record.parent() {
        oer_tools_os_durable::create_directories(
            fs,
            directory,
            oer_tools_os_durable::jsonl::Durability::Cached,
        )?;
    }
    oer_tools_os_durable::write(
        fs,
        record,
        chip.as_bytes(),
        oer_tools_os_durable::NEW_FILE_MODE,
    )
    .map_err(|error| format!("write {}: {error}", record.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use oer_tools_os_durable::{Errno, Fault, Memory, Operation};

    use super::*;

    const RECORD: &str = "/cache/oer/devices/020000000001.chip";

    #[test]
    fn a_chip_record_that_cannot_be_read_is_no_unknown_chip() {
        let fs = Memory::new();
        let record = Path::new(RECORD);
        // No record, or an empty one: no write or probe saw the chip.
        assert_eq!(chip_in(&fs, record), Ok(None));
        fs.put(record, b"\n").unwrap();
        assert_eq!(chip_in(&fs, record), Ok(None));
        fs.put(record, b"esp32s31\n").unwrap();
        assert_eq!(chip_in(&fs, record), Ok(Some("esp32s31".to_owned())));
        // A record that cannot be read: the refusal, never a chip to ask
        // the ROM for.
        fs.fail(Operation::Read, Fault::Refuse(Errno::ACCESS));
        let error = chip_in(&fs, record).unwrap_err();
        assert!(
            matches!(&error, crate::host::Unreadable::Path { path, .. } if *path == record),
            "{error:?}"
        );
    }

    #[test]
    fn a_remembered_chip_replaces_the_last_and_a_failed_write_is_an_error() {
        let fs = Memory::new();
        let record = Path::new(RECORD);
        // The cache's directories are made with the record.
        remember_in(&fs, record, "esp32s31").unwrap();
        assert_eq!(chip_in(&fs, record), Ok(Some("esp32s31".to_owned())));
        remember_in(&fs, record, "esp32c5").unwrap();
        assert_eq!(chip_in(&fs, record), Ok(Some("esp32c5".to_owned())));
        fs.fail(Operation::Create, Fault::Refuse(Errno::IO));
        let error = remember_in(&fs, record, "esp32s31")
            .unwrap_err()
            .to_string();
        assert!(error.starts_with(&format!("write {RECORD}: ")), "{error}");
        fs.heal();
        assert_eq!(
            fs.names(Path::new("/cache/oer/devices")).unwrap(),
            [std::ffi::OsString::from("020000000001.chip")]
        );
    }
}
