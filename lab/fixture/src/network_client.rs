//! Typed, secret-safe station profiles and DHCP/ping observations for linux-net.
use oer_os_process::deadline::{Bound, Left, Moment};
use oer_portable_time_values::{DomainDuration, DomainInstant};
use serde::{Deserialize, Serialize};
use std::{fmt, net::Ipv4Addr, time::Duration};

pub const CONTRACT: &str = "schema=17 station_ap=ht20,ht40,he20 legacy_ap=dsss client=ht,non-ht client_security=open,wpa2 client_ipv4=none,static,dhcp client_session=status,ping,disconnect client_ping=100x1s observer=20,40 managed=1 rfkill=restore";

/// The echo requests of a session's one series, and the time between two:
/// [`CONTRACT`]'s `client_ping`.
pub const ECHO_COUNT: u32 = 100;
pub const ECHO_INTERVAL: Duration = Duration::from_secs(1);
/// How long that series may take.
pub const ECHO_BOUND: Duration = ECHO_INTERVAL
    .saturating_mul(ECHO_COUNT)
    .saturating_add(Duration::from_secs(15));
/// How long a session lives.
const SESSION: Duration = Duration::from_secs(240);

type Result<T> = std::result::Result<T, &'static str>;

/// The arguments of `ping` for that series, but for the address.
pub fn ping_arguments() -> Vec<String> {
    format!(
        "-n -c {ECHO_COUNT} -i {} -W 1 -I wlan0",
        ECHO_INTERVAL.as_secs()
    )
    .split(' ')
    .map(str::to_owned)
    .collect()
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Security {
    Open,
    Wpa2,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phy {
    Ht,
    NonHt,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Ipv4 {
    None {},
    Static { address: String },
    Dhcp {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub ssid_hex: String,
    pub security: Security,
    #[serde(default)]
    pub passphrase: Option<String>,
    pub frequency_mhz: u16,
    pub phy: Phy,
    pub ipv4: Ipv4,
}
impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("ssid_bytes", &(self.ssid_hex.len() / 2))
            .field("security", &self.security)
            .field("frequency_mhz", &self.frequency_mhz)
            .field("phy", &self.phy)
            .field("ipv4", &self.ipv4)
            .finish_non_exhaustive()
    }
}
impl Profile {
    pub fn parse(input: &str) -> Result<Self> {
        if input.len() > 2048 {
            return Err("oversized station profile");
        }
        let value: Self =
            serde_json::from_str(input).map_err(|_| "invalid station JSON profile")?;
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<()> {
        if self.ssid_hex.is_empty()
            || self.ssid_hex.len() > 64
            || !self.ssid_hex.len().is_multiple_of(2)
            || !self.ssid_hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid station SSID encoding");
        }
        if !(2412..=2472).contains(&self.frequency_mhz)
            || !(self.frequency_mhz - 2412).is_multiple_of(5)
        {
            return Err("invalid station frequency");
        }
        match (self.security, self.passphrase.as_deref()) {
            (Security::Open, None) => {}
            (Security::Wpa2, Some(p))
                if (8..=63).contains(&p.len())
                    && p.bytes().all(|b| b.is_ascii_graphic() || b == b' ') => {}
            _ => return Err("station security and credential disagree"),
        }
        if let Ipv4::Static { address } = &self.ipv4 {
            parse_cidr(address)?;
        }
        Ok(())
    }
    /// Only the operator's private configuration file receives this
    /// string. The supplicant's control socket lies in `control`, which
    /// must be one plain word of the configuration: a UTF-8 path without
    /// space or control characters.
    pub fn supplicant(&self, control: &std::path::Path) -> Result<String> {
        self.validate()?;
        let control = control
            .to_str()
            .filter(|path| {
                !path.is_empty() && !path.chars().any(|c| c.is_whitespace() || c.is_control())
            })
            .ok_or("station control directory is not one plain word")?;
        let mut config = format!(
            "ctrl_interface=DIR={control}\np2p_disabled=1\nmac_addr=0\npreassoc_mac_addr=0\nnetwork={{\n    disabled=1\n    ssid={}\n    scan_freq={}\n",
            self.ssid_hex, self.frequency_mhz
        );
        match self.security {
            Security::Open => config.push_str("    key_mgmt=NONE\n    auth_alg=OPEN\n"),
            Security::Wpa2 => {
                let p = self
                    .passphrase
                    .as_deref()
                    .ok_or("missing station credential")?
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                config.push_str(&format!(
                    "    psk=\"{p}\"\n    key_mgmt=WPA-PSK\n    proto=RSN\n    pairwise=CCMP\n"
                ));
            }
        }
        if self.phy == Phy::NonHt {
            config.push_str("    disable_ht=1\n    disable_vht=1\n    disable_he=1\n");
        }
        config.push_str("}\n");
        Ok(config)
    }
    pub fn setup(&self) -> String {
        let address = match &self.ipv4 {
            Ipv4::None {} => "none",
            Ipv4::Dhcp {} => "dhcp",
            Ipv4::Static { address } => address,
        };
        format!("{address} {}\n", self.frequency_mhz)
    }
}

pub fn usable(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_link_local()
}
/// The length of a network's prefix: 1 to 32 bits.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Prefix(u8);

impl Prefix {
    /// The prefix of the mask `mask`; none where its ones are not all before
    /// its zeros, or it has no ones.
    fn of(mask: u32) -> Option<Self> {
        let prefix = Self::try_from(u8::try_from(mask.leading_ones()).ok()?).ok()?;
        (prefix.mask() == mask).then_some(prefix)
    }

    /// Its ones, then its zeros.
    const fn mask(self) -> u32 {
        !(u32::MAX.unbounded_shr(self.0 as u32))
    }
}

impl TryFrom<u8> for Prefix {
    type Error = &'static str;

    fn try_from(bits: u8) -> Result<Self> {
        if (1..=32).contains(&bits) {
            Ok(Self(bits))
        } else {
            Err("a prefix is 1 to 32 bits")
        }
    }
}

impl From<Prefix> for u8 {
    fn from(prefix: Prefix) -> Self {
        prefix.0
    }
}

impl fmt::Display for Prefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub fn parse_cidr(text: &str) -> Result<(Ipv4Addr, Prefix)> {
    let (ip, prefix) = text.split_once('/').ok_or("invalid station CIDR")?;
    let ip = ip.parse().map_err(|_| "invalid station IPv4 address")?;
    let prefix = prefix
        .parse::<u8>()
        .map_err(|_| "invalid station prefix")?
        .try_into()?;
    if !usable(ip) {
        return Err("unusable station CIDR");
    }
    Ok((ip, prefix))
}

/// The laptop's CLOCK_BOOTTIME: monotonic, and it counts while the laptop
/// sleeps. The DHCP hooks and the session, two processes, share it.
#[derive(Clone, Copy, Debug)]
pub enum LaptopBoot {}

/// A moment of that clock.
pub type BootInstant = DomainInstant<LaptopBoot>;

/// The moment `seconds` after the laptop's start; none where the clock cannot
/// name it.
pub fn boot_instant(seconds: u64) -> Option<BootInstant> {
    seconds.checked_mul(1_000_000).map(BootInstant::from_micros)
}

/// A moment of [`LaptopBoot`] in the lease's file: whole seconds.
mod boot_seconds {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    use super::{BootInstant, boot_instant};

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde's `with` calls it by reference"
    )]
    pub(super) fn serialize<S: Serializer>(at: &BootInstant, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_u64(at.as_micros() / 1_000_000)
    }

    pub(super) fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<BootInstant, D::Error> {
        boot_instant(u64::deserialize(from)?).ok_or_else(|| D::Error::custom("no such moment"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub prefix: Prefix,
    pub router: Ipv4Addr,
    pub server: Ipv4Addr,
    #[serde(with = "boot_seconds")]
    pub obtained_at: BootInstant,
    /// Wall-clock adjustments do not extend a lease.
    #[serde(with = "boot_seconds")]
    pub expires_at: BootInstant,
}
impl Lease {
    pub fn from_hook_options(
        now: BootInstant,
        option: impl Fn(&str) -> Result<String>,
    ) -> Result<Self> {
        Self::from_options(
            &option("ip")?,
            &option("subnet")?,
            &option("router")?,
            &option("serverid")?,
            &option("lease")?,
            now,
        )
    }

    pub fn from_options(
        ip: &str,
        subnet: &str,
        routers: &str,
        server: &str,
        lifetime: &str,
        now: BootInstant,
    ) -> Result<Self> {
        let address = ip.parse::<Ipv4Addr>().map_err(|_| "invalid DHCP address")?;
        let mask = u32::from(
            subnet
                .parse::<Ipv4Addr>()
                .map_err(|_| "invalid DHCP subnet")?,
        );
        let prefix = Prefix::of(mask).ok_or("noncontiguous or unusable DHCP subnet")?;
        let mut words = routers.split_whitespace();
        let router = words
            .next()
            .ok_or("missing DHCP router")?
            .parse::<Ipv4Addr>()
            .map_err(|_| "invalid DHCP router")?;
        if words.next().is_some() {
            return Err("ambiguous DHCP routers");
        }
        let server = server
            .parse::<Ipv4Addr>()
            .map_err(|_| "invalid DHCP server")?;
        let seconds = lifetime
            .parse::<u32>()
            .map_err(|_| "invalid DHCP lifetime")?;
        if seconds == 0
            || !usable(address)
            || !usable(router)
            || !usable(server)
            || address == router
            || (u32::from(address) & mask) != (u32::from(router) & mask)
        {
            return Err("unusable DHCP lease");
        }
        // A network of 31 or 32 bits has endpoints alone.
        let host = u32::from(address) & !mask;
        let gateway_host = u32::from(router) & !mask;
        if host == 0 || host == !mask || gateway_host == 0 || gateway_host == !mask {
            return Err("DHCP address is a subnet endpoint");
        }
        Ok(Self {
            address,
            prefix,
            router,
            server,
            obtained_at: now,
            expires_at: now
                .checked_add(DomainDuration::from_secs(seconds))
                .ok_or("DHCP expiration overflow")?,
        })
    }
    pub fn active(&self, now: BootInstant) -> bool {
        self.obtained_at <= now && now < self.expires_at
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hook {
    Deconfig,
    Bound,
    Renew,
    LeaseFail,
    Nak,
}
impl Hook {
    pub fn parse(event: &str, interface: &str) -> Result<Self> {
        if interface != "wlan0" {
            return Err("DHCP hook names another interface");
        }
        match event {
            "deconfig" => Ok(Self::Deconfig),
            "bound" => Ok(Self::Bound),
            "renew" => Ok(Self::Renew),
            "leasefail" => Ok(Self::LeaseFail),
            "nak" => Ok(Self::Nak),
            _ => Err("unknown DHCP event"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionCommand {
    Status,
    Ping,
    Disconnect,
}

/// A session's life on the clock `M` of its own process, which a test moves
/// itself.
pub struct SessionState<M> {
    end: Bound<M>,
    series: Series,
}

/// Whether the session's one series of echoes was asked for.
enum Series {
    Unasked,
    Asked,
}

impl<M: Moment> SessionState<M> {
    /// A session that starts at `now`.
    pub fn new(now: M) -> Self {
        Self {
            end: Bound::after(now, SESSION),
            series: Series::Unasked,
        }
    }

    /// What is left of the session at `now`.
    ///
    /// # Errors
    /// Nothing is.
    pub fn remaining(&self, now: M) -> Result<Duration> {
        match self.end.remaining(now) {
            Left::For(left) => Ok(left),
            Left::Spent => Err("station session timed out"),
        }
    }

    /// Start the session's one series of echoes at `now`: how long it may
    /// take.
    ///
    /// # Errors
    /// The series was started before, or nothing is left of the session.
    pub fn ping(&mut self, now: M) -> Result<Duration> {
        let left = self.remaining(now)?;
        match self.series {
            Series::Asked => Err("station ping already executed"),
            Series::Unasked => {
                self.series = Series::Asked;
                Ok(left.min(ECHO_BOUND))
            }
        }
    }
}
impl SessionCommand {
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim_end_matches(['\r', '\n']) {
            "status" => Ok(Self::Status),
            "ping" => Ok(Self::Ping),
            "disconnect" => Ok(Self::Disconnect),
            _ => Err("unknown station session command"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ping {
    pub sent: u32,
    pub received: u32,
    pub interval_ms: u64,
}
impl Ping {
    pub fn parse(text: &str, status: i32) -> Result<Self> {
        if ![0, 1].contains(&status) {
            return Err("station ping command failed");
        }
        let rows = text
            .lines()
            .filter(|s| s.contains("packets transmitted"))
            .collect::<Vec<_>>();
        let [row] = rows.as_slice() else {
            return Err("missing or repeated station ping summary");
        };
        let parts = row.split_whitespace().collect::<Vec<_>>();
        let [sent, "packets", "transmitted,", received, "received,", ..] = parts.as_slice() else {
            return Err("invalid station ping summary");
        };
        let sent = sent
            .parse::<u32>()
            .map_err(|_| "invalid station ping sent count")?;
        let received = received
            .parse::<u32>()
            .map_err(|_| "invalid station ping received count")?;
        if sent != ECHO_COUNT
            || received > sent
            // iputils without -w returns success for any received reply,
            // including partial loss; no replies produce exit status 1.
            || (status == 0 && received == 0)
            || (status == 1 && received != 0)
        {
            return Err("contradictory station ping result");
        }
        Ok(Self {
            sent,
            received,
            interval_ms: ECHO_INTERVAL.as_secs().saturating_mul(1_000),
        })
    }
}

#[cfg(test)]
mod tests;
