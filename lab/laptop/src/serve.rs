//! The laptop as an access point: our `hostapd` and the DHCP server of its network. Both are children of the service,
//! which end with it.
//!
//! It serves on the interface that the stand file names, made anew: the host's NetworkManager leaves that name alone
//! (`lab/router/stand/networkmanager`), and takes one of any other name for itself.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use oer_lab_capture::channel::{ChannelWidth, Ghz2_4Channel, Tuned};
use oer_lab_capture::{Machine, quote};
use oer_lab_records::laptop::{
    LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork, LaptopServed, PROTECTED_BSSID,
    PROTECTED_REKEY_SECONDS, SERVED_ADDRESS,
};
use oer_lab_records::router::{
    ManagementProtection, PersonalTransition, RouterChannelWidth, RouterSecurity, RsnOverriding,
};

use crate::Result;
use crate::radio::Radio;

/// How long the network may take to come up: `hostapd` looks for others first, over every channel.
const UP: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);

/// A network to serve.
pub struct Served {
    ssid: String,
    passphrase: String,
    channel: Ghz2_4Channel,
    network: LaptopNetwork,
    country: String,
}

impl core::fmt::Debug for Served {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Served({:?}, {:?})", self.channel, self.network)
    }
}

const fn width(network: LaptopNetwork) -> ChannelWidth {
    match network {
        LaptopNetwork::Dsss
        | LaptopNetwork::Ht {
            width: RouterChannelWidth::Mhz20,
            ..
        } => ChannelWidth::Mhz20,
        LaptopNetwork::Ht {
            width: RouterChannelWidth::Mhz40Above,
            ..
        } => ChannelWidth::Mhz40Above,
        LaptopNetwork::Ht {
            width: RouterChannelWidth::Mhz40Below,
            ..
        } => ChannelWidth::Mhz40Below,
    }
}

const fn recorded(width: ChannelWidth) -> RouterChannelWidth {
    match width {
        ChannelWidth::Mhz20 => RouterChannelWidth::Mhz20,
        ChannelWidth::Mhz40Above => RouterChannelWidth::Mhz40Above,
        ChannelWidth::Mhz40Below => RouterChannelWidth::Mhz40Below,
    }
}

impl Served {
    /// # Errors
    /// A value that no such network has, or that would be another line of the program's file.
    pub fn new(
        ssid: &str,
        passphrase: &str,
        channel: u8,
        network: LaptopNetwork,
        country: &str,
    ) -> Result<Self> {
        if !(1..=32).contains(&ssid.len()) {
            return Err(format!("the SSID is {} bytes, not 1 to 32", ssid.len()));
        }
        if !(8..=63).contains(&passphrase.len())
            || !passphrase.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
        {
            return Err("the passphrase must be 8 to 63 printable ASCII bytes".to_owned());
        }
        if let LaptopNetwork::Ht {
            security: RouterSecurity::Wpa2(ManagementProtection::Off),
            beacons: LaptopBeacons::Protected,
            ..
        } = network
        {
            return Err("beacons are protected where management frames are".to_owned());
        }
        if country.len() != 2 || !country.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Err("the country is not two uppercase letters".to_owned());
        }
        if let LaptopNetwork::Ht {
            coexistence:
                LaptopCoexistence::Heeded { scan_seconds }
                | LaptopCoexistence::HeededUnscanned { scan_seconds },
            ..
        } = network
            // IEEE Std 802.11-2024, 9.4.2.57, "BSS Channel Width Trigger Scan Interval".
            && !(10..=900).contains(&scan_seconds)
        {
            return Err(format!(
                "a network asks its stations for a scan every 10 to 900 s, not {scan_seconds}"
            ));
        }
        let channel = match Ghz2_4Channel::new(channel, width(network)) {
            Ok(on) if channel <= 13 => on,
            Ok(_) | Err(_) => {
                return Err(format!(
                    "{:?} on {channel} is no channel among 2.4 GHz's 1 to 13",
                    width(network)
                ));
            }
        };
        Ok(Self {
            ssid: ssid.to_owned(),
            passphrase: passphrase.to_owned(),
            channel,
            network,
            country: country.to_owned(),
        })
    }

    /// The program's file.
    fn configuration(&self, interface: &str) -> String {
        let mut lines = vec![
            format!("interface={interface}"),
            "driver=nl80211".to_owned(),
            format!(
                "ssid2={}",
                self.ssid
                    .bytes()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            ),
            format!("country_code={}", self.country),
            format!("channel={}", self.channel.primary()),
            "auth_algs=1".to_owned(),
            "wpa=2".to_owned(),
            "rsn_pairwise=CCMP".to_owned(),
            format!("wpa_passphrase={}", self.passphrase),
        ];
        let mut say = |line: &str| lines.push(line.to_owned());
        let security = match self.network {
            LaptopNetwork::Dsss => {
                say("hw_mode=b");
                say("supported_rates=10 20 55 110");
                say("basic_rates=10 20");
                say("wmm_enabled=0");
                RouterSecurity::Wpa2(ManagementProtection::Off)
            }
            LaptopNetwork::Ht {
                security,
                coexistence,
                beacons,
                name,
                ..
            } => {
                if name == LaptopName::Protected {
                    say("ssid_protection=1");
                }
                if beacons == LaptopBeacons::Protected {
                    say("beacon_prot=1");
                    say(&format!("wpa_group_rekey={PROTECTED_REKEY_SECONDS}"));
                }
                say("hw_mode=g");
                say("ieee80211n=1");
                say("wmm_enabled=1");
                say(match self.channel.width() {
                    ChannelWidth::Mhz20 => "ht_capab=[SHORT-GI-20]",
                    ChannelWidth::Mhz40Above => "ht_capab=[HT40+][SHORT-GI-20][SHORT-GI-40]",
                    ChannelWidth::Mhz40Below => "ht_capab=[HT40-][SHORT-GI-20][SHORT-GI-40]",
                });
                match coexistence {
                    LaptopCoexistence::Ignored => {
                        say("noscan=1");
                        say("ht_coex=0");
                    }
                    LaptopCoexistence::Heeded { scan_seconds } => {
                        say("noscan=0");
                        say("ht_coex=1");
                        say(&format!("obss_interval={scan_seconds}"));
                    }
                    LaptopCoexistence::HeededUnscanned { scan_seconds } => {
                        say("noscan=0");
                        say("ht_coex=1");
                        say(&format!("obss_interval={scan_seconds}"));
                        say("oer_ht40_unscanned=1");
                    }
                }
                security
            }
        };
        match security {
            RouterSecurity::Wpa2(ManagementProtection::Off) => {
                say("wpa_key_mgmt=WPA-PSK");
                say("ieee80211w=0");
            }
            RouterSecurity::Wpa2(ManagementProtection::Offered) => {
                say("wpa_key_mgmt=WPA-PSK WPA-PSK-SHA256");
                say("ieee80211w=1");
            }
            RouterSecurity::Wpa2(ManagementProtection::Required) => {
                say("wpa_key_mgmt=WPA-PSK WPA-PSK-SHA256");
                say("ieee80211w=2");
            }
            RouterSecurity::Wpa3 => {
                say("wpa_key_mgmt=SAE");
                say("ieee80211w=2");
                say("sae_pwe=2");
            }
            RouterSecurity::Wpa2AndWpa3 {
                overriding,
                transition,
            } => {
                say(match overriding {
                    RsnOverriding::Without | RsnOverriding::With => {
                        "wpa_key_mgmt=SAE WPA-PSK WPA-PSK-SHA256"
                    }
                    RsnOverriding::Alone => "wpa_key_mgmt=WPA-PSK WPA-PSK-SHA256",
                });
                say("ieee80211w=1");
                say("sae_require_mfp=1");
                say("sae_pwe=2");
                match overriding {
                    RsnOverriding::Without => {}
                    RsnOverriding::With | RsnOverriding::Alone => {
                        say("rsn_override_key_mgmt=SAE");
                        say("rsn_override_pairwise=CCMP");
                        say("rsn_override_mfp=2");
                    }
                }
                match transition {
                    PersonalTransition::Open => {}
                    PersonalTransition::Over => say("transition_disable=0x01"),
                }
            }
        }
        lines.join("\n") + "\n"
    }
}

/// The program's line of its state, or of a station.
fn says(line: &str, interface: &str, what: &str) -> bool {
    line.trim()
        .strip_prefix(interface)
        .and_then(|rest| rest.strip_prefix(": "))
        .is_some_and(|rest| rest.starts_with(what))
}

impl<M: Machine> Radio<M> {
    /// Serve `served` by the program `hostapd` until `cancelled`: `ready` is called once it is on the air. The radio is
    /// taken before; its settling removes what is left.
    ///
    /// # Errors
    /// The network did not come up, or it ended by itself.
    pub fn serve(
        &mut self,
        served: &Served,
        hostapd: &Path,
        ready: impl FnOnce(),
        cancelled: impl Fn() -> bool,
    ) -> Result<LaptopServed> {
        self.take()?;
        let hostapd = hostapd
            .to_str()
            .ok_or("the program's place is no text")
            .map_err(str::to_owned)
            .and_then(quote)?;
        let mut program = self.machine.start(&self.serve_script(served, &hostapd))?;
        let output = program
            .take_stdout()
            .ok_or("hostapd has no output")
            .map_err(str::to_owned)?;
        let joins = Arc::new(AtomicU32::new(0));
        let (up, comes) = mpsc::sync_channel(1);
        let last = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&last);
        let counted = Arc::clone(&joins);
        let interface = self.interface.clone();
        // It ends with the program's output.
        std::thread::spawn(move || {
            for line in BufReader::new(output)
                .lines()
                .map_while(core::result::Result::ok)
            {
                if says(&line, &interface, "AP-ENABLED") {
                    // One that came up again tells nobody.
                    let _told: core::result::Result<(), _> = up.try_send(());
                } else if says(&line, &interface, "AP-STA-CONNECTED") {
                    counted.fetch_add(1, Ordering::SeqCst);
                } else {
                    // What it says before the network is up is why it did not come. Later lines name stations.
                    *kept.lock().unwrap_or_else(PoisonError::into_inner) = line;
                }
            }
        });
        let ends = |child: &mut oer_os_process::owned::Child, why: String| match child.stop() {
            Ok(_) => why,
            Err(error) => format!("{why}; hostapd did not end: {error}"),
        };
        if comes.recv_timeout(UP).is_err() {
            let last = last.lock().unwrap_or_else(PoisonError::into_inner).clone();
            return Err(ends(
                &mut program,
                format!("hostapd did not bring the network up; it said last: {last}"),
            ));
        }
        let serves = self.serves(served, &mut program, ready, cancelled);
        match (serves, program.stop()) {
            (Ok((began, ended)), Ok(_)) => Ok(LaptopServed {
                began,
                ended,
                joins: joins.load(Ordering::SeqCst),
            }),
            (Err(why), Ok(_)) => Err(why),
            (Ok(_), Err(error)) => Err(format!("hostapd did not end: {error}")),
            (Err(why), Err(error)) => Err(format!("{why}; hostapd did not end: {error}")),
        }
    }

    /// From the network's first beacon on.
    fn serves(
        &mut self,
        served: &Served,
        program: &mut oer_os_process::owned::Child,
        ready: impl FnOnce(),
        cancelled: impl Fn() -> bool,
    ) -> Result<(RouterChannelWidth, RouterChannelWidth)> {
        let began = self.width()?;
        let mut addresses = match served.network {
            LaptopNetwork::Dsss => None,
            LaptopNetwork::Ht { .. } => Some(self.machine.start(&self.addresses_script())?),
        };
        ready();
        while !cancelled() {
            if let Some(status) = program.try_wait().map_err(|error| error.to_string())? {
                return Err(format!("hostapd ended by itself: {status}"));
            }
            if let Some(addresses) = &mut addresses
                && let Some(status) = addresses.try_wait().map_err(|error| error.to_string())?
            {
                return Err(format!(
                    "the network's DHCP server ended by itself: {status}"
                ));
            }
            std::thread::sleep(POLL);
        }
        let ended = self.width()?;
        if let Some(mut addresses) = addresses {
            addresses
                .stop()
                .map_err(|error| format!("the network's DHCP server did not end: {error}"))?;
        }
        Ok((began, ended))
    }

    /// How wide the network is, by the radio.
    fn width(&mut self) -> Result<RouterChannelWidth> {
        let line = self.machine.run(&format!(
            "iw dev {} info | grep '^[[:space:]]*channel '
",
            self.interface
        ))?;
        match line.trim().strip_prefix("channel ").and_then(Tuned::read) {
            Some(Tuned::On(on)) => Ok(recorded(on.width())),
            Some(Tuned::NoHt(_)) => Ok(RouterChannelWidth::Mhz20),
            Some(Tuned::Other(_)) | None => {
                Err("the radio's channel line is unreadable".to_owned())
            }
        }
    }

    /// `hostapd` over a file of its own, which only this user reads and which is gone with the settling.
    fn serve_script(&self, served: &Served, hostapd: &str) -> String {
        format!(
            "set -e\n{phy}\numask 077\nrm -rf {state}/served\nmkdir {state}/served\n\
             cat > {state}/served/hostapd.conf <<'OER_HOSTAPD'\n{file}OER_HOSTAPD\n\
             iw phy \"$phy\" interface add {interface} type managed addr {address}\n\
             exec stdbuf -oL {hostapd} {state}/served/hostapd.conf\n",
            phy = self.phy(),
            state = self.state,
            file = served.configuration(&self.interface),
            interface = self.interface,
            address = match served.network {
                LaptopNetwork::Ht {
                    beacons: LaptopBeacons::Protected,
                    ..
                } => PROTECTED_BSSID,
                LaptopNetwork::Ht { .. } | LaptopNetwork::Dsss =>
                    "\"$(cat /sys/class/ieee80211/\"$phy\"/macaddress)\"",
            },
        )
    }

    /// It says nothing to a station that asks for an address it never gave, as a server that has no record of it has to
    /// (RFC 2131, 4.3.2): most networks a station comes to do the same. The router's server refuses one.
    fn addresses_script(&self) -> String {
        let [a, b, c, _] = SERVED_ADDRESS.octets();
        format!(
            "set -e\nip address add {SERVED_ADDRESS}/24 dev {interface}\n\
             exec dnsmasq --keep-in-foreground --conf-file=/dev/null --port=0 --interface={interface} --bind-interfaces \
             --dhcp-range={a}.{b}.{c}.100,{a}.{b}.{c}.199,1h --dhcp-leasefile={state}/served/leases \
             --pid-file= --log-facility=/dev/null\n",
            state = self.state,
            interface = self.interface,
        )
    }
}

#[cfg(test)]
mod tests;
