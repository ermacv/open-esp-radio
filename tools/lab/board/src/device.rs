//! The attached development boards and what a process does with one while
//! it holds its device lock: write an image bundle, start it, reset it and
//! read its console.
//!
//! A board is found by its USB serial number, the MAC of an Espressif USB
//! Serial/JTAG port. Its chip is not visible on USB; it is known once a
//! write or a probe connected to its ROM, which records it in the user's
//! cache (`devices/<MAC>.chip`).

use std::path::{Path, PathBuf};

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
            chip: known_chip(&mac)?,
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

/// The chip a write or a probe last saw on the board with `mac`: absent
/// when none saw it (no record, or an empty one). A record that could not
/// be found or read is the error: the ROM is not asked again on it.
pub fn known_chip(mac: &DeviceId) -> crate::Result<Option<String>> {
    Ok(chip_in(&chip_record(mac)?)?)
}

/// The chip the record at `record` names, absent without one.
fn chip_in(record: &Path) -> Result<Option<String>, crate::host::Unreadable> {
    Ok(crate::host::text_if_present(record)?.filter(|chip| !chip.is_empty()))
}

fn chip_record(mac: &DeviceId) -> crate::Result<PathBuf> {
    Ok(
        oer_tools_os_durable::xdg::path(oer_tools_os_durable::xdg::Base::Cache, "devices")?
            .join(format!("{}.chip", mac.compact())),
    )
}

pub fn remember_chip(mac: &DeviceId, chip: &str) -> crate::Result<()> {
    let path = chip_record(mac)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, chip)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_record_that_cannot_be_read_is_no_unknown_chip() {
        let cache = tempfile::tempdir().unwrap();
        let record = cache.path().join("020000000001.chip");
        // No record, or an empty one: no write or probe saw the chip.
        assert_eq!(chip_in(&record), Ok(None));
        std::fs::write(&record, "\n").unwrap();
        assert_eq!(chip_in(&record), Ok(None));
        std::fs::write(&record, "esp32s31\n").unwrap();
        assert_eq!(chip_in(&record), Ok(Some("esp32s31".to_owned())));
        // A record that cannot be read: the refusal, never a chip to ask
        // the ROM for.
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&record).unwrap();
        let error = chip_in(&record).unwrap_err();
        assert!(
            matches!(&error, crate::host::Unreadable::Path { path, .. } if *path == record),
            "{error:?}"
        );
    }
}
