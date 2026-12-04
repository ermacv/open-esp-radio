//! The hub port that powers a board, found on the host instead of written in
//! the stand file, and whether that port may be switched off.
//!
//! The board's USB location in sysfs names its parent hub and port
//! (`3-8.3.4.4` hangs on port 4 of hub `3-8.3.4`). `uhubctl` confirms that
//! the hub switches power per port and has that port. A port is switched off
//! only when the one device below it is the board itself: not a hub, nothing
//! behind it, and nothing on the port's USB 3 companion (its sysfs `peer`),
//! which `uhubctl` switches with it. A port the stand file marks `protected`,
//! one missing from a hub's `switchable` list when it has one, and one known
//! to keep its power (`keeps-power`) are refused too, and so is a port
//! whose sysfs could not be read ([`Refusal::Unreadable`]): what hangs on
//! it is then unknown.

use std::path::{Path, PathBuf};

use oer_tools_lab_model::{Hub, Stand, hubs::HubStatus};
use oer_tools_os_durable::FileSystem;

use crate::host::{self, Unreadable};

/// The sysfs USB device directory of this host.
pub const SYSFS_USB_DEVICES: &str = "/sys/bus/usb/devices";

/// The USB device class of a hub.
const HUB_CLASS: &str = "09";

/// The hub port that powers a board and may be switched off.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PowerPort {
    /// The hub's USB location (`uhubctl -l`).
    pub hub: String,
    pub port: u8,
    /// The stand file's id of the hub, when it describes it.
    pub hub_id: Option<String>,
}

impl std::fmt::Display for PowerPort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.hub_id {
            Some(id) => write!(formatter, "{id} ({}) port {}", self.hub, self.port),
            None => write!(formatter, "{} port {}", self.hub, self.port),
        }
    }
}

/// Where a board at USB `location` hangs: its hub location and port.
pub fn parent(location: &str) -> Option<(&str, u8)> {
    let (hub, port) = location.rsplit_once('.')?;
    Some((hub, port.parse().ok()?))
}

/// Why the hub port that powers a board may not be switched off.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The hub, the stand file's hub policy or what hangs on the port
    /// refuses to switch it.
    Refused(String),
    /// What the decision needs could not be read: whatever hangs on the
    /// port is unknown, so it is not switched.
    Unreadable(Unreadable),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(why) => formatter.write_str(why),
            Self::Unreadable(unreadable) => write!(formatter, "{unreadable}"),
        }
    }
}

impl From<Unreadable> for Refusal {
    fn from(unreadable: Unreadable) -> Self {
        Self::Unreadable(unreadable)
    }
}

/// The hub port that powers the board at USB `location` in the sysfs device
/// directory `devices` of `fs`, as `report` (`uhubctl`'s, read by
/// `oer_tools_lab_model::hubs::parse`) and `stand` describe the hubs, or why
/// it may not be switched off.
pub fn power_port(
    fs: &dyn FileSystem,
    devices: &Path,
    report: &[HubStatus],
    stand: Option<&Stand>,
    location: &str,
) -> Result<PowerPort, Refusal> {
    let refused = |why: String| Refusal::Refused(why);
    let (hub, port) =
        parent(location).ok_or_else(|| refused(format!("USB {location} hangs on no hub port")))?;
    let status = report
        .iter()
        .find(|status| status.location == hub)
        .ok_or_else(|| refused(format!("uhubctl reports no hub {hub}")))?;
    if !status.per_port_power {
        return Err(refused(format!("hub {hub} does not switch power per port")));
    }
    if !status.ports.iter().any(|candidate| candidate.port == port) {
        return Err(refused(format!("hub {hub} has no port {port}")));
    }
    let described =
        stand.and_then(|stand| stand.hubs.iter().find(|candidate| candidate.usb2 == hub));
    if let Some(described) = described {
        refused_by_stand(described, port).map_err(refused)?;
    }
    only_the_board_below(fs, devices, hub, port, location)?;
    Ok(PowerPort {
        hub: hub.to_owned(),
        port,
        hub_id: described.map(|hub| hub.id.clone()),
    })
}

fn refused_by_stand(hub: &Hub, port: u8) -> Result<(), String> {
    // The stand file numbers a hub's ports as `u32`.
    let number = u32::from(port);
    if hub.protected.contains(&number) {
        return Err(format!(
            "port {port} of hub {} is protected in the stand file",
            hub.id
        ));
    }
    if !hub.switchable.is_empty() && !hub.switchable.contains(&number) {
        return Err(format!(
            "port {port} of hub {} is not in its switchable list in the stand file",
            hub.id
        ));
    }
    if hub.keeps_power.contains(&number) {
        return Err(format!(
            "port {port} of hub {} keeps its power when switched off (stand file)",
            hub.id
        ));
    }
    Ok(())
}

/// The one device below `hub`'s `port` is the board at `location`, which is
/// no hub and carries nothing, and the port's USB 3 companion is empty.
/// Every read that fails, but for the absence each one asks about, refuses.
fn only_the_board_below(
    fs: &dyn FileSystem,
    devices: &Path,
    hub: &str,
    port: u8,
    location: &str,
) -> Result<(), Refusal> {
    let node = port_node(fs, devices, hub, port)?
        .ok_or_else(|| Refusal::Refused(format!("sysfs has no port {port} of hub {hub}")))?;
    // The kernel links `device` only while the port carries one.
    match linked_name(fs, &node.join("device"))? {
        Some(attached) if attached == location => {}
        Some(attached) => {
            return Err(Refusal::Refused(format!(
                "port {port} of hub {hub} carries USB {attached}, not the board"
            )));
        }
        None => {
            return Err(Refusal::Refused(format!(
                "port {port} of hub {hub} carries no device"
            )));
        }
    }
    // Every USB device node has its class: one that is missing could not be
    // read.
    let class = devices.join(location).join("bDeviceClass");
    if host::text(fs, &class)? == HUB_CLASS {
        return Err(Refusal::Refused(format!(
            "USB {location} is a hub, not a board"
        )));
    }
    let below = format!("{location}.");
    if let Some(other) = names(fs, devices)?
        .into_iter()
        .find(|name| name.starts_with(&below))
    {
        return Err(Refusal::Refused(format!(
            "USB {other} hangs behind the board's port"
        )));
    }
    // A USB 2 port without a USB 3 companion has no `peer` link.
    if let Some(peer) = linked_path(fs, &node.join("peer"))?
        && let Some(attached) = linked_name(fs, &peer.join("device"))?
    {
        return Err(Refusal::Refused(format!(
            "the USB 3 companion of port {port} of hub {hub} carries USB {attached}"
        )));
    }
    Ok(())
}

/// The sysfs node of `hub`'s `port`: `<hub>/<hub>:<interface>/<hub>-port<port>`,
/// absent when the hub's node or that port is not in sysfs. The hub's
/// interfaces are looked at in name order, so the first one that carries
/// the port answers whatever order the file system lists them in.
fn port_node(
    fs: &dyn FileSystem,
    devices: &Path,
    hub: &str,
    port: u8,
) -> Result<Option<PathBuf>, Unreadable> {
    let name = format!("{hub}-port{port}");
    let interface_prefix = format!("{hub}:");
    let directory = devices.join(hub);
    let Some(mut entries) = host::entries_if_present(fs, &directory)? else {
        return Ok(None);
    };
    entries.sort();
    for entry in entries {
        if !entry.to_string_lossy().starts_with(&interface_prefix) {
            continue;
        }
        let node = directory.join(entry).join(&name);
        if host::present(&node, fs.metadata(&node))?
            .is_some_and(|node| node.kind == oer_tools_os_durable::Kind::Directory)
        {
            return Ok(Some(node));
        }
    }
    Ok(None)
}

/// Where the link at `link` points, absent where there is no link.
fn linked_path(fs: &dyn FileSystem, link: &Path) -> Result<Option<PathBuf>, Unreadable> {
    Ok(
        host::present(link, fs.read_link(link))?.map(|target| match link.parent() {
            Some(parent) => parent.join(target),
            None => target,
        }),
    )
}

/// The name of what the link at `link` points to, absent where there is no
/// link.
fn linked_name(fs: &dyn FileSystem, link: &Path) -> Result<Option<String>, Unreadable> {
    Ok(host::present(link, fs.read_link(link))?.and_then(|target| {
        target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }))
}

/// The USB device nodes in `devices`, without their interfaces, in name
/// order whatever order the file system lists them in.
fn names(fs: &dyn FileSystem, devices: &Path) -> Result<Vec<String>, Unreadable> {
    let mut names: Vec<String> = host::entries(fs, devices)?
        .into_iter()
        .map(|entry| entry.to_string_lossy().into_owned())
        .filter(|name| !name.contains(':'))
        .collect();
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests;
