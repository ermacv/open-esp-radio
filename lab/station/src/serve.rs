//! The file of `hostapd` for a network of the laboratory's, by whichever radio serves it.

use oer_lab_capture::channel::{ChannelWidth, Ghz2_4Channel, Tuned};
use oer_lab_records::laptop::{
    LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork, PROTECTED_REKEY_SECONDS,
};
use oer_lab_records::router::{
    ManagementProtection, PersonalTransition, RouterChannelWidth, RouterSecurity, RsnOverriding,
};

use crate::Result;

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

const fn asked(network: LaptopNetwork) -> ChannelWidth {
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

/// How wide a network is by the line `channel …` of `iw dev … info`.
///
/// # Errors
/// It is no such line.
pub fn width(line: &str) -> Result<RouterChannelWidth> {
    match line.trim().strip_prefix("channel ").and_then(Tuned::read) {
        Some(Tuned::On(on)) => Ok(match on.width() {
            ChannelWidth::Mhz20 => RouterChannelWidth::Mhz20,
            ChannelWidth::Mhz40Above => RouterChannelWidth::Mhz40Above,
            ChannelWidth::Mhz40Below => RouterChannelWidth::Mhz40Below,
        }),
        Some(Tuned::NoHt(_)) => Ok(RouterChannelWidth::Mhz20),
        Some(Tuned::Other(_)) | None => Err("the radio's channel line is unreadable".to_owned()),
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
        let channel = match Ghz2_4Channel::new(channel, asked(network)) {
            Ok(on) if channel <= 13 => on,
            Ok(_) | Err(_) => {
                return Err(format!(
                    "{:?} on {channel} is no channel among 2.4 GHz's 1 to 13",
                    asked(network)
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

    /// What it is.
    pub const fn network(&self) -> LaptopNetwork {
        self.network
    }

    /// The program's file.
    pub fn configuration(&self, interface: &str) -> String {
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

#[cfg(test)]
mod tests;
