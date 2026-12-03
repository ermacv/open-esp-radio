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

/// A line of `uhubctl`'s report that is neither of the two shapes it
/// prints without an action, so the report is not read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreadLine {
    /// Its number, from 1.
    pub number: usize,
    /// The line, without its line end.
    pub text: String,
    pub shape: Unread,
}

/// Which shape a line of `uhubctl`'s report failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unread {
    /// `Current status for hub ` with no location after it.
    HeaderWithoutLocation,
    /// A port line before any hub's header.
    PortBeforeHeader,
    /// A port line without a `:` and the status word after it.
    PortWithoutState,
    /// A port line whose number is not a `u8` (`bNbrPorts` is a byte).
    PortNumberNotByte,
    /// A line that is neither a hub's header nor a port line.
    NeitherHeaderNorPort,
}

impl std::fmt::Display for UnreadLine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shape = match self.shape {
            Unread::HeaderWithoutLocation => "a hub's header without its location",
            Unread::PortBeforeHeader => "a port before any hub's header",
            Unread::PortWithoutState => "a port without its state",
            Unread::PortNumberNotByte => "a port whose number is not one of 0..=255",
            Unread::NeitherHeaderNorPort => "neither a hub's header nor a port",
        };
        write!(
            formatter,
            "uhubctl's report line {} `{}` is {shape}",
            self.number, self.text
        )
    }
}

impl std::error::Error for UnreadLine {}

/// `uhubctl`'s report: per hub whether it switches power per port, and its
/// ports' power and connection state and the device each holds. The ports
/// after a header are that header's hub's, never another's. Every line is a
/// hub's header or a port line, the two shapes `uhubctl` prints without an
/// action; the first line that is neither refuses the report.
pub fn parse(report: &str) -> Result<Vec<HubStatus>, UnreadLine> {
    let mut hubs: Vec<HubStatus> = Vec::new();
    for (index, line) in report.lines().enumerate() {
        let unread = |shape| UnreadLine {
            number: index.saturating_add(1),
            text: line.to_owned(),
            shape,
        };
        if let Some(rest) = line.strip_prefix("Current status for hub ") {
            let mut words = rest.trim_start().splitn(2, char::is_whitespace);
            let location = words
                .next()
                .filter(|location| !location.is_empty())
                .ok_or_else(|| unread(Unread::HeaderWithoutLocation))?;
            // `[<description>, ppps]`; a header without a description
            // names a hub that does not switch per port.
            let per_port_power = words
                .next()
                .is_some_and(|description| description.trim_end_matches(']').ends_with(", ppps"));
            hubs.push(HubStatus {
                location: location.to_owned(),
                per_port_power,
                ports: Vec::new(),
            });
            continue;
        }
        let rest = line
            .trim_start()
            .strip_prefix("Port ")
            .ok_or_else(|| unread(Unread::NeitherHeaderNorPort))?;
        let hub = hubs
            .last_mut()
            .ok_or_else(|| unread(Unread::PortBeforeHeader))?;
        let (number, state) = rest
            .split_once(':')
            .filter(|(_, state)| !state.trim().is_empty())
            .ok_or_else(|| unread(Unread::PortWithoutState))?;
        let port = number
            .trim()
            .parse::<u8>()
            .map_err(|_| unread(Unread::PortNumberNotByte))?;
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
    Ok(hubs)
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
