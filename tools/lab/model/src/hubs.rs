//! `uhubctl`'s report of the stand's hubs, read by one parser: per hub its
//! ports' power and connection state and the device each holds. Only the LAB
//! service runs `uhubctl`; its clients read the report it returns.
#![forbid(unsafe_code)]

/// One hub section of `uhubctl`'s report.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubStatus {
    /// Its USB location, such as `3-8.3.4`.
    pub location: String,
    /// Whether it switches power per port (`ppps`).
    pub per_port_power: bool,
    pub ports: Vec<PortStatus>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortStatus {
    pub port: u8,
    pub powered: bool,
    pub connected: bool,
    /// The attached device's `vid:pid` and, when its description ends in
    /// one, its MAC (an Espressif USB Serial/JTAG port's serial number).
    pub device: Option<(String, Option<crate::device_id::DeviceId>)>,
}

/// `uhubctl`'s report: per hub whether it switches power per port, and its
/// ports' power and connection state and the device each holds. The ports
/// after a header are that header's hub's, never another's.
pub fn parse(report: &str) -> Vec<HubStatus> {
    let mut hubs: Vec<HubStatus> = Vec::new();
    // A line read as neither a header nor a port is skipped, and with it
    // what it reported: a header with nothing after `hub ` (its ports are
    // skipped too, having no hub), an indented header, a port line before
    // any header, a port line without a `:` after its number, and a port
    // number above 255 (a hub has at most 255 ports: `bNbrPorts` is a
    // byte).
    for line in report.lines() {
        if let Some(rest) = line.strip_prefix("Current status for hub ") {
            let mut words = rest.trim_start().splitn(2, char::is_whitespace);
            if let Some(location) = words.next().filter(|location| !location.is_empty()) {
                // `[<description>, ppps]`; a header without a description
                // names a hub that does not switch per port.
                let description = words.next().unwrap_or_default();
                hubs.push(HubStatus {
                    location: location.to_owned(),
                    per_port_power: description.trim_end_matches(']').ends_with(", ppps"),
                    ports: Vec::new(),
                });
            }
            continue;
        }
        let Some(hub) = hubs.last_mut() else {
            continue;
        };
        let Some(rest) = line.trim_start().strip_prefix("Port ") else {
            continue;
        };
        let Some((number, state)) = rest.split_once(':') else {
            continue;
        };
        let Ok(port) = number.trim().parse::<u8>() else {
            continue;
        };
        let (flags, device) = match state.split_once('[') {
            Some((flags, device)) => (flags, Some(device.trim_end().trim_end_matches(']'))),
            None => (state, None),
        };
        let words = flags.split_whitespace().collect::<Vec<_>>();
        let device = device.and_then(|device| {
            let id = device.split_whitespace().next()?.to_owned();
            // An Espressif USB Serial/JTAG port reports its MAC as the last
            // word; other devices' descriptions end otherwise.
            let serial = device
                .split_whitespace()
                .last()
                .and_then(|last| crate::device_id::DeviceId::parse(last).ok());
            Some((id, serial))
        });
        hub.ports.push(PortStatus {
            port,
            powered: words.contains(&"power"),
            connected: words.contains(&"connect"),
            device,
        });
    }
    hubs
}

/// Whether port `port` of hub `location` is powered in `report`: that
/// hub's own section, not its USB 3 companion's.
pub fn powered(report: &[HubStatus], location: &str, port: u8) -> Option<bool> {
    report
        .iter()
        .find(|hub| hub.location == location)?
        .ports
        .iter()
        .find(|status| status.port == port)
        .map(|status| status.powered)
}

#[cfg(test)]
mod tests;
