//! The stand router (OpenWrt), brought to a HIL profile and verified over
//! SSH. The router is a lab router: the profile is committed and its
//! previous settings are not restored.
//!
//! Each step is one script on the router's `sh -s` ([`plan`] lists them,
//! the README explains them):
//!
//! 1. the staged wireless changes, as option paths only: any refuses the
//!    run, since the profile's commit would take them along;
//! 2. the wireless configuration, filtered on the router to the
//!    [`ALLOWED_OPTIONS`] of the `wifi-device` and `wifi-iface` sections:
//!    the radio is a 2.4 GHz `wifi-device`; the AP section an AP
//!    `wifi-iface` of it; no other enabled `wifi-iface` of the radio
//!    carries the stand's SSID;
//! 3. the regulatory domain of the radio's UCI `country`, set and awaited
//!    up to [`REGULATORY_ATTEMPTS`] checks, a [`REGULATORY_PAUSE`] apart: a
//!    freshly booted router keeps
//!    the world domain (`00`, no-IR on channels 12 and 13) until a radio
//!    starts with its country; then the radio's channels as its PHY lists
//!    them: the profile's channel is offered and neither disabled nor no-IR
//!    in the regulatory domain;
//! 4. the profile: on the radio `channel`, `htmode` (its [`StationChannel`]),
//!    `beacon_int` [`BEACON_INTERVAL`] and `disabled=0`, on the AP
//!    section `ssid`, `disabled=0` and `hidden=0`; `uci commit wireless`;
//!    `wifi reload`;
//! 5. the configuration again: the committed profile, and exactly one
//!    enabled `wifi-iface` of the radio with the stand's SSID;
//! 6. the AP interface, up to [`SETTLE_ATTEMPTS`] times [`SETTLE_PAUSE`]
//!    apart: an AP on the profile's channel at its width (40 MHz centred on
//!    its secondary's side), with the stand's SSID; its `addr` is the
//!    stand's BSSID.
//!
//! The lower-MAC HIL profile leaves encryption unchanged. A station profile sets its security with CCMP, a short
//! GTK rekey interval and whether others on the channel are heeded; [`admit`] comes before it and [`runs`] after.
//! Keys are write-only: the generated passphrase reaches `uci batch` on
//! stdin, never an argument list, and secret buffers are zeroized. Every
//! read is filtered there by an allowlist, and the host refuses any line
//! outside it. An SSID is kept only as whether it is the stand's. The SSH
//! target, the interface, every SSID and the full BSSID appear in no
//! message, error or `Debug`. Optional run command evidence redacts secrets
//! and retains stderr; configuration stdout is never recorded.
//! Values reach the remote shell quoted by shlex, inside the script on stdin.

use std::{fmt, time::Duration};

use oer_lab_capture::{
    channel::{Ghz2_4Channel, Tuned, describe},
    quote,
};
use oer_lab_records::router::{
    ManagementProtection, PersonalTransition, RouterChannelWidth, RouterCoexistence, RouterFormat,
    RouterSecurity, RouterToldNetwork, RsnOverriding,
};
use oer_protocols_ieee80211_wire::channel::Frequency;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_regulatory::Country;
use zeroize::Zeroizing;

pub use crate::ssh::{Remote, Result};
use crate::{channel::StationChannel, mac::Mac, ssh::token};

mod told;

pub use told::end as end_told;

/// The radio's `beacon_int`.
pub const BEACON_INTERVAL: BeaconInterval = match BeaconInterval::new(TimeUnits::new(100)) {
    Some(interval) => interval,
    None => panic!("a beacon interval is not zero"),
};
/// How many times the AP interface is read after the reload.
pub const SETTLE_ATTEMPTS: u32 = 16;
/// The pause between two of those: 15 pauses, 30 s in all.
pub const SETTLE_PAUSE: Duration = Duration::from_secs(2);
/// The options of the wireless configuration that leave the router; every
/// other one (`key`, `sae_password`, `auth_secret`, `wpa_psk_file`, …) stays
/// there.
pub const ALLOWED_OPTIONS: [&str; 19] = [
    "device",
    "mode",
    "disabled",
    "hidden",
    "ssid",
    "band",
    "hwmode",
    "channel",
    "htmode",
    "beacon_int",
    "country",
    "encryption",
    "ieee80211ax",
    "ieee80211r",
    "ieee80211w",
    "wpa_group_rekey",
    "rsn_override",
    "ht_coex",
    "noscan",
];
/// The section types whose lines leave the router.
pub const ALLOWED_TYPES: [&str; 2] = ["wifi-device", "wifi-iface"];

/// A UCI section name: letters, digits and `_`.
fn section_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Step 3's checks of the regulatory domain.
pub const REGULATORY_ATTEMPTS: u32 = 10;
/// The pause between two of those: 9 pauses, 9 s in all.
pub const REGULATORY_PAUSE: Duration = Duration::from_secs(1);

/// Step 3, first: set the regulatory domain of `country` and wait until the
/// router reports it.
pub fn regulatory_script(country: Country) -> String {
    let country = letters(country);
    format!(
        "iw reg set {country} && attempt=0 && until iw reg get | grep -q '^country {country}:'; \
         do attempt=$((attempt + 1)) && test \"$attempt\" -lt {REGULATORY_ATTEMPTS} && sleep {} \
         || exit 1; done",
        REGULATORY_PAUSE.as_secs()
    )
}

/// The two letters of `country`.
fn letters(country: Country) -> String {
    country.code().map(char::from).iter().collect()
}

/// Step 1: the staged changes, cut to their option paths on the router.
pub const CHANGES: &str =
    "changes=$(uci changes wireless) && printf '%s\\n' \"$changes\" | sed 's/=.*//'";

/// Step 2 and 5: the wireless configuration, filtered on the router to the
/// allowed section types and options.
pub fn show_script() -> String {
    format!(
        "config=$(uci show wireless) && printf '%s\\n' \"$config\" | grep -E \
         '^wireless\\.[^.=]+=({})$|^wireless\\.[^.=]+\\.({})='",
        ALLOWED_TYPES.join("|"),
        ALLOWED_OPTIONS.join("|")
    )
}

enum Security {
    Unchanged,
    Station {
        password_identifier: Option<String>,
        joined: RouterSecurity,
        passphrase: Zeroizing<String>,
        coexistence: RouterCoexistence,
    },
}

/// What a station profile's network is, beside its channel.
pub struct Station<'a> {
    pub ssid: &'a str,
    pub passphrase: &'a str,
    /// The name of the password in SAE, where it has one.
    pub password_identifier: Option<&'a str>,
    pub security: RouterSecurity,
    pub coexistence: RouterCoexistence,
}

/// What OpenWrt and its `hostapd` call a [`RouterSecurity`].
struct Words {
    /// `encryption`.
    encryption: &'static str,
    /// `ieee80211w`: none, offered or required.
    protection: &'static str,
    /// `rsn_override`. 2 takes SAE out of the RSN element.
    ///
    /// SOURCE: OpenWrt 25.12.5, `/usr/share/ucode/wifi/iface.uc:188`, read on the router 2026-12-28.
    overriding: &'static str,
    /// What the running network offers to authenticate by, in any order.
    ///
    /// SOURCE: OpenWrt 25.12.5, `/usr/share/ucode/wifi/iface.uc`, `wpa_key_mgmt`.
    offers: &'static [&'static str],
}

const fn words(security: RouterSecurity) -> Words {
    use ManagementProtection::{Off, Offered, Required};
    const PSK: &[&str] = &["WPA-PSK"];
    const PSK_PROTECTED: &[&str] = &["WPA-PSK", "WPA-PSK-SHA256"];
    let (encryption, protection, overriding, offers) = match security {
        RouterSecurity::Wpa2(Off) => ("psk2+ccmp", "0", "0", PSK),
        RouterSecurity::Wpa2(Offered) => ("psk2+ccmp", "1", "0", PSK_PROTECTED),
        RouterSecurity::Wpa2(Required) => ("psk2+ccmp", "2", "0", PSK_PROTECTED),
        RouterSecurity::Wpa3 => ("sae+ccmp", "2", "0", &["SAE"] as &[&str]),
        RouterSecurity::Wpa2AndWpa3 { overriding, .. } => {
            const BOTH: &[&str] = &["SAE", "WPA-PSK", "WPA-PSK-SHA256"];
            let (word, offers) = match overriding {
                RsnOverriding::Without => ("0", BOTH),
                RsnOverriding::With => ("1", BOTH),
                RsnOverriding::Alone => ("2", PSK_PROTECTED),
            };
            ("sae-mixed+ccmp", "1", word, offers)
        }
    };
    Words {
        encryption,
        protection,
        overriding,
        offers,
    }
}

/// The seconds between two scans that a network asks of its stations.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.57, "BSS Channel Width Trigger Scan Interval": 10 to 900.
const SCAN_SECONDS: core::ops::RangeInclusive<u16> = 10..=900;

/// The most octets of a password's identifier here: those that a station of ours and one of the vendor's have.
const IDENTIFIER_MAX: usize = 32;

/// Whether a network of `security` may have its password under `identifier`.
///
/// # Errors
/// It has no SAE, or one of the two does not go into the program's line, whose parts `|` divides, or into a list that a
/// shell takes apart by its spaces.
fn named(identifier: &str, passphrase: &str, security: RouterSecurity) -> Result<()> {
    if matches!(security, RouterSecurity::Wpa2(_)) {
        return Err(
            "a password has an identifier in SAE alone, and the network has none".to_owned(),
        );
    }
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
    if !(1..=IDENTIFIER_MAX).contains(&identifier.len()) || !identifier.bytes().all(plain) {
        return Err(format!(
            "a password's identifier is 1 to {IDENTIFIER_MAX} letters, digits, `.`, `_` and `-`"
        ));
    }
    if passphrase.contains(['|', ' ']) {
        return Err("a password with an identifier has no `|` and no space".to_owned());
    }
    Ok(())
}

fn ssid_fits(ssid: &str) -> Result<()> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err(format!("the SSID is {} bytes, not 1 to 32", ssid.len()));
    }
    if ssid.chars().any(char::is_control) {
        return Err("the SSID holds a control character".to_owned());
    }
    Ok(())
}

fn passphrase_fits(passphrase: &str) -> Result<()> {
    let printable = passphrase.bytes().all(|byte| (0x20..=0x7e).contains(&byte));
    if !(8..=63).contains(&passphrase.len()) || !printable {
        return Err("the passphrase must be 8 to 63 printable ASCII bytes".to_owned());
    }
    Ok(())
}

/// A run's wireless profile; a station profile uses the isolated station network.
pub struct Profile {
    radio: String,
    ap_section: String,
    interface: String,
    channel: StationChannel,
    ssid: Zeroizing<String>,
    security: Security,
    group_rekey: Duration,
    /// The host whose UDP and TCP the station network forwards both ways.
    forward_host: Option<std::net::Ipv4Addr>,
    /// The network of the radio of which this one's beacons tell.
    told: Option<told::Told>,
}

impl fmt::Debug for Profile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Profile")
            .field("radio", &self.radio)
            .field("ap_section", &self.ap_section)
            .field("channel", &self.channel)
            .finish_non_exhaustive()
    }
}

impl Profile {
    /// The profile of `radio` (the `wifi-device` section) and `ap_section`
    /// (the `wifi-iface`), whose network device is `interface`, on
    /// `channel` with `ssid`.
    pub fn new(
        radio: &str,
        ap_section: &str,
        interface: &str,
        channel: StationChannel,
        ssid: &str,
    ) -> Result<Self> {
        for (name, value) in [
            ("[router].radio", radio),
            ("[router].ap_section", ap_section),
        ] {
            if !section_name(value) {
                return Err(format!(
                    "{name} is no named UCI section (letters, digits and `_`)"
                ));
            }
        }
        if !token(interface) {
            return Err(
                "[router].wireless_interface holds characters other than letters, \
                 digits, `.`, `_`, `-` and `@`"
                    .to_owned(),
            );
        }
        ssid_fits(ssid)?;
        Ok(Self {
            radio: radio.to_owned(),
            ap_section: ap_section.to_owned(),
            interface: interface.to_owned(),
            channel,
            ssid: Zeroizing::new(ssid.to_owned()),
            security: Security::Unchanged,
            group_rekey: crate::station_wpa2::GROUP_REKEY,
            forward_host: None,
            told: None,
        })
    }

    /// A station profile: `station` on the isolated network, with CCMP.
    /// Callers generate the SSID and passphrase with [`crate::credentials`]
    /// for each run. The passphrase is write-only and zeroized on drop.
    pub fn station(
        radio: &str,
        ap_section: &str,
        interface: &str,
        channel: StationChannel,
        station: &Station<'_>,
    ) -> Result<Self> {
        let Station {
            ssid,
            passphrase,
            password_identifier,
            security,
            coexistence,
        } = *station;
        if let RouterCoexistence::Heeded { scan_seconds } = coexistence
            && !SCAN_SECONDS.contains(&scan_seconds)
        {
            return Err(format!(
                "a network asks its stations for a scan every {} to {} s, not {scan_seconds}",
                SCAN_SECONDS.start(),
                SCAN_SECONDS.end()
            ));
        }
        passphrase_fits(passphrase)?;
        if let Some(identifier) = password_identifier {
            named(identifier, passphrase, security)?;
        }
        let mut profile = Self::new(radio, ap_section, interface, channel, ssid)?;
        profile.security = Security::Station {
            password_identifier: password_identifier.map(str::to_owned),
            joined: security,
            passphrase: Zeroizing::new(passphrase.to_owned()),
            coexistence,
        };
        Ok(profile)
    }

    /// This profile, whose station network forwards UDP and TCP between
    /// its stations and `host`, a run's load generator or TCP peer.
    pub fn forwarding_host(mut self, host: std::net::Ipv4Addr) -> Self {
        self.forward_host = Some(host);
        self
    }

    /// This profile, a station's of HE, whose beacons tell of `network` too.
    ///
    /// # Errors
    /// The profile is without HE, where OpenWrt makes no set, or the network's words are none.
    pub fn telling(mut self, network: &RouterToldNetwork) -> Result<Self> {
        if self.channel.ieee80211ax() != "1" || !self.station_network() {
            return Err("a network of the router tells of another one with HE alone".to_owned());
        }
        if network.ssid == *self.ssid {
            return Err("the told network has the name of the one that tells of it".to_owned());
        }
        self.told = Some(told::Told::new(network)?);
        Ok(self)
    }

    fn htmode(&self) -> &'static str {
        self.channel.htmode()
    }

    /// Its primary channel's number.
    fn primary(&self) -> u8 {
        self.channel.channel().primary()
    }

    /// Whether others on its channels are heeded.
    fn heeds(&self) -> bool {
        matches!(
            self.security,
            Security::Station {
                coexistence: RouterCoexistence::Heeded { .. },
                ..
            }
        )
    }

    fn station_network(&self) -> bool {
        !matches!(self.security, Security::Unchanged)
    }

    /// The one line that may be shown of the profile.
    pub fn describe(&self) -> String {
        format!(
            "radio {} and AP section {}: channel {}, {}, beacon interval {} TU",
            self.radio,
            self.ap_section,
            self.primary(),
            self.htmode(),
            BEACON_INTERVAL.units().get()
        )
    }

    /// Step 3: the channels of the radio's PHY, filtered on the router to
    /// the frequency lines.
    fn channels_script(&self) -> Result<String> {
        Ok(format!(
            "phy=$(ubus call iwinfo phyname {} | jsonfilter -e '@.phyname') && test -n \"$phy\" \
             && info=$(iw phy \"$phy\" info) && printf '%s\\n' \"$info\" | grep -E \
             '^[[:space:]]*\\* [0-9]+(\\.[0-9]+)? MHz \\['",
            quote(&format!("{{\"section\":\"{}\"}}", self.radio))?
        ))
    }

    /// Step 4: the profile, committed and reloaded.
    fn apply_script(&self) -> Result<Zeroizing<String>> {
        let set = |section: &str, option: &str, value: &str| -> Result<String> {
            Ok(format!(
                "uci set {}",
                quote(&format!("wireless.{section}.{option}={value}"))?
            ))
        };
        let mut steps = Zeroizing::new(vec![
            set(&self.radio, "channel", &self.primary().to_string())?,
            set(&self.radio, "htmode", self.htmode())?,
            set(
                &self.radio,
                "beacon_int",
                &BEACON_INTERVAL.units().get().to_string(),
            )?,
            set(&self.radio, "disabled", "0")?,
            set(&self.ap_section, "ssid", &self.ssid)?,
            set(&self.ap_section, "disabled", "0")?,
            set(&self.ap_section, "hidden", "0")?,
        ]);
        match &self.security {
            Security::Unchanged => {}
            Security::Station {
                joined,
                coexistence,
                ..
            } => {
                let words = words(*joined);
                steps.push(set(&self.ap_section, "encryption", words.encryption)?);
                steps.push(set(&self.ap_section, "ieee80211r", "0")?);
                steps.push(set(&self.ap_section, "ieee80211w", words.protection)?);
                steps.push(set(&self.ap_section, "rsn_override", words.overriding)?);
                let options = quote(&RADIO.option(&self.radio))?;
                // Only a line of ours can lie there: `admit` refused any other.
                steps.push(format!("{{ uci -q delete {options} || true; }}"));
                let (heeds, forced) = coexisting(*coexistence);
                steps.push(set(&self.radio, "ht_coex", heeds)?);
                steps.push(set(&self.radio, "noscan", forced)?);
                if let RouterCoexistence::Heeded { scan_seconds } = coexistence {
                    steps.push(format!(
                        "uci add_list {}",
                        quote(&format!(
                            "{}={SCAN_INTERVAL}={scan_seconds}",
                            RADIO.option(&self.radio)
                        ))?
                    ));
                }
                if says_over(*joined) {
                    steps.push(format!(
                        "uci add_list {}",
                        quote(&format!(
                            "{}={TRANSITION_DISABLE}={PERSONAL_OVER}",
                            NETWORK.option(&self.ap_section)
                        ))?
                    ));
                }
                if let Some(basic) = self.channel.he_basic_set() {
                    steps.push(format!(
                        "uci add_list {}",
                        quote(&format!(
                            "wireless.{}.hostapd_options={HE_BASIC_SET}={basic}",
                            self.radio
                        ))?
                    ));
                }
                steps.push(set(
                    &self.ap_section,
                    "wpa_group_rekey",
                    &self.group_rekey.as_secs().to_string(),
                )?);
            }
        }
        if self.station_network() {
            steps.push(set(&self.radio, "ieee80211ax", self.channel.ieee80211ax())?);
            steps.push(set(
                &self.ap_section,
                "network",
                crate::station::network::NAME,
            )?);
            steps.push(set(&self.ap_section, "isolate", "1")?);
            if let Some(told) = &self.told {
                for setting in told
                    .settings(&self.radio, self.group_rekey.as_secs())
                    .iter()
                {
                    steps.push(format!("uci set {}", quote(setting)?));
                }
            }
        }
        steps.push("uci commit wireless".to_owned());
        if self.station_network() {
            // Recreate the selected AP: a hot reload can update the SSID while
            // retaining the previous bridge membership of its live netdev.
            steps.push(format!("wifi down {}", quote(&self.radio)?));
            steps.push(format!("wifi up {}", quote(&self.radio)?));
        } else {
            steps.push("wifi reload".to_owned());
        }
        let settings = Zeroizing::new(steps.join(" && "));
        if let Security::Station {
            passphrase,
            password_identifier,
            ..
        } = &self.security
        {
            let key = Zeroizing::new(quote(passphrase)?);
            let lines = NETWORK.option(&self.ap_section);
            let named = Zeroizing::new(match password_identifier {
                Some(identifier) => format!(
                    "add_list {lines}={HASH_TO_ELEMENT}={ALONE}\nadd_list {lines}={}\n",
                    quote(&Zeroizing::new(format!(
                        "{SAE_PASSWORD}={}|id={identifier}",
                        passphrase.as_str()
                    )))?
                ),
                None => String::new(),
            });
            let told = match &self.told {
                Some(told) => told.batch()?,
                None => Zeroizing::new(String::new()),
            };
            // A heredoc feeds libuci's batch parser directly. Even on the
            // router, no process gets the key in argv. Printable ASCII
            // validation excludes newlines and delimiter injection.
            // UCI's cli.c::uci_batch returns 0 even on a command error;
            // require empty diagnostics as well, without reading back the key.
            Ok(Zeroizing::new(format!(
                "set +x\n{{\n{}\nuci -q delete {}\ndiagnostic=$(uci batch 2>&1 <<'OER_STATION_WPA2_KEY'\n\
                 set wireless.{}.key={}\n{}{}OER_STATION_WPA2_KEY\n)\nbatch_status=$?\n\
                 if test \"$batch_status\" -ne 0 || test -n \"$diagnostic\"; then printf '%s\\n' \"$diagnostic\" >&2; exit 1; fi\n\
                 {}\n}} >/dev/null",
                told::away(&self.radio)?,
                quote(&lines)?,
                self.ap_section,
                key.as_str(),
                named.as_str(),
                told.as_str(),
                settings.as_str()
            )))
        } else {
            Ok(settings)
        }
    }
}

/// `hostapd`'s word for the seconds between two scans, for which OpenWrt has no setting.
const SCAN_INTERVAL: &str = "obss_interval";
/// Its word for a radio whose first network sends one beacon for all.
const SET: &str = "mbssid";
/// Its word for the HE-MCSs that a network demands, for which OpenWrt has none either.
const HE_BASIC_SET: &str = "he_basic_mcs_nss_set";

/// `hostapd`'s word for the bits of the Transition Disable KDE, for which this OpenWrt has no setting, and the bit of a
/// personal network's.
const TRANSITION_DISABLE: &str = "transition_disable";
const PERSONAL_OVER: &str = "0x01";

/// Its words for a password of SAE, which may have an identifier behind it, and for how a password becomes an element:
/// by its hash alone, which a password with an identifier asks for (IEEE Std 802.11-2024, 12.4.4.2.3).
const SAE_PASSWORD: &str = "sae_password";
const HASH_TO_ELEMENT: &str = "sae_pwe";
const ALONE: &str = "1";
/// The name by which [`runs`] asks for the identifier: the password before it stays on the router.
const PASSWORD_IDENTIFIER: &str = "password_identifier";

/// Whether the network tells its stations that its transition is over.
const fn says_over(security: RouterSecurity) -> bool {
    matches!(
        security,
        RouterSecurity::Wpa2AndWpa3 {
            transition: PersonalTransition::Over,
            ..
        }
    )
}

/// A list of `hostapd`'s own lines among OpenWrt's settings, in which one of ours may lie.
struct OwnLines {
    /// The list, in the section of a radio or of a network.
    list: &'static str,
    /// The shell's patterns of a line that has our word and not our value, and of one of ours.
    alike: &'static str,
    ours: &'static str,
}

/// Where [`SCAN_INTERVAL`] and [`HE_BASIC_SET`] go; and [`TRANSITION_DISABLE`], [`HASH_TO_ELEMENT`] and [`SAE_PASSWORD`].
///
/// SOURCE: OpenWrt 25.12.5, `/usr/share/ucode/wifi/ap.uc:541`, read on the router 2026-12-28: each string of
/// `hostapd_bss_options` goes into the network's section of the program's file, behind all that OpenWrt writes.
const RADIO: OwnLines = OwnLines {
    list: "hostapd_options",
    alike: "obss_interval=|obss_interval=*[!0-9]*|he_basic_mcs_nss_set=|he_basic_mcs_nss_set=*[!0-9]*",
    ours: "obss_interval=*|he_basic_mcs_nss_set=*",
};
const NETWORK: OwnLines = OwnLines {
    list: "hostapd_bss_options",
    alike: "",
    ours: "transition_disable=0x01|sae_pwe=1|sae_password=*\"|id=\"*",
};

impl OwnLines {
    fn option(&self, section: &str) -> String {
        format!("wireless.{section}.{}", self.list)
    }

    /// Shell that sets `whose` to who wrote the list of `section`: `nobody`, `us` where each line is ours, or
    /// `another`. The lines themselves stay on the router.
    fn whose(&self, section: &str) -> Result<String> {
        let alike = match self.alike {
            "" => String::new(),
            alike => format!("{alike}) whose=another;;\n"),
        };
        Ok(format!(
            "set -f\nwhose=nobody\nfor line in $(uci -q get {}); do\ncase \"$line\" in\n\
             {alike}{}) test \"$whose\" = another || whose=us;;\n\
             *) whose=another;;\nesac\ndone\nset +f\n",
            quote(&self.option(section))?,
            self.ours
        ))
    }
}

/// `ht_coex` and `noscan`. With `noscan` this `hostapd` reads no report of a station, whatever `ht_coex` says,
/// and does not look for others itself before it is 40 MHz wide.
///
/// SOURCE: `lab/linux-net/hostapd/300-noscan.patch`, OpenWrt's, `hostapd_2040_coex_action`.
const fn coexisting(coexistence: RouterCoexistence) -> (&'static str, &'static str) {
    match coexistence {
        RouterCoexistence::Ignored => ("0", "1"),
        RouterCoexistence::Heeded { .. } => ("1", "0"),
    }
}

/// Whether the router can run `channel`'s mode, before anything of it is changed: the stand file's
/// `phys` name it, the radio offers it, and nobody else's lines lie where ours go ([`OwnLines`]).
///
/// # Errors
/// Which of them it is.
pub fn admit(
    remote: &mut dyn Remote,
    (radio, ap_section): (&str, &str),
    channel: StationChannel,
    phys: &[String],
) -> Result<()> {
    if !section_name(radio) {
        return Err("[router].radio is no named UCI section (letters, digits and `_`)".to_owned());
    }
    if !section_name(ap_section) {
        return Err(
            "[router].ap_section is no named UCI section (letters, digits and `_`)".to_owned(),
        );
    }
    let (word, mode) = channel.mode();
    if !phys.iter().any(|phy| phy == word) {
        return Err(format!("the stand file's [router].phys have no `{word}`"));
    }
    let answer = remote
        .run(&format!(
            "set -e\n{}echo \"$whose\"\n{}echo \"$whose\"\nubus call iwinfo info {} | jsonfilter -e '@.htmodes[*]'\n",
            RADIO.whose(radio)?,
            NETWORK.whose(ap_section)?,
            quote(&format!("{{\"device\":\"{radio}\"}}"))?
        ))
        .map_err(|_| "the router did not say what its radio offers".to_owned())?;
    let mut lines = answer.lines().map(str::trim);
    for (section, own) in [(radio, &RADIO), (ap_section, &NETWORK)] {
        match lines.next() {
            Some("nobody" | "us") => {}
            Some("another") => {
                return Err(format!(
                    "the router's {section}.{} hold lines that are not ours: look at them there",
                    own.list
                ));
            }
            Some(_) | None => {
                return Err(format!(
                    "the router's answer on its {} is of no known form",
                    own.list
                ));
            }
        }
    }
    match mode {
        Some(mode) if !lines.any(|offered| offered == mode) => {
            Err(format!("the router's radio does not offer {mode}"))
        }
        Some(_) | None => Ok(()),
    }
}

/// The end state's settings: the AP section `ap_section` off, no told network, and no line of ours ([`OwnLines`]) left on it
/// or on `radio`, where a run that was cut leaves one. Another's lines stay.
///
/// # Errors
/// A name is no word of the remote shell.
pub fn park_script(radio: &str, ap_section: &str) -> Result<String> {
    Ok(format!(
        "set -e\n{}\n{}if test \"$whose\" = us; then uci delete {}; fi\n\
         {}if test \"$whose\" = us; then uci delete {}; fi\n\
         uci set {}\nuci commit wireless\nwifi reload\n",
        told::away(radio)?,
        RADIO.whose(radio)?,
        quote(&RADIO.option(radio))?,
        NETWORK.whose(ap_section)?,
        quote(&NETWORK.option(ap_section))?,
        quote(&format!("wireless.{ap_section}.disabled=1"))?
    ))
}

/// The lines of the running program's file that say what the network is; each is ours to see, and the
/// others, credentials among them, stay on the router.
const RADIO_LINES: [&str; 8] = [
    "ieee80211n",
    "ieee80211ax",
    "ht_capab",
    "ht_coex",
    "noscan",
    SCAN_INTERVAL,
    HE_BASIC_SET,
    SET,
];
const NETWORK_LINES: [&str; 7] = [
    "wpa",
    "wpa_key_mgmt",
    "wpa_pairwise",
    "ieee80211w",
    "rsn_override_key_mgmt",
    TRANSITION_DISABLE,
    HASH_TO_ELEMENT,
];

/// Hold what the router runs against `profile`: OpenWrt makes the program's file of the settings, by
/// rules of its own.
///
/// # Errors
/// The first line that differs, by its name and what it says.
pub fn runs(remote: &mut dyn Remote, profile: &Profile) -> Result<()> {
    let Security::Station {
        joined,
        coexistence,
        ref password_identifier,
        ..
    } = profile.security
    else {
        return Ok(());
    };
    let script = format!(
        "set +x\nset -e\nphy=$(ubus call iwinfo phyname {} | jsonfilter -e '@.phyname')\n\
         case \"$phy\" in phy[0-9]*) ;; *) exit 1;; esac\n\
         awk -F= -v iface={} '\n\
         $1==\"interface\" || $1==\"bss\" {{selected=($2==iface); if(selected) print \"found=1\"}}\n\
         $1 ~ /^({})$/ {{print}}\nselected && $1 ~ /^({})$/ {{print}}\n\
         selected && $1==\"{SAE_PASSWORD}\" && match($0, /[|]id=[^|]*$/) \
         {{print \"{PASSWORD_IDENTIFIER}=\" substr($0, RSTART+4)}}' \
         \"/var/run/hostapd-$phy.conf\"",
        quote(&format!("{{\"section\":\"{}\"}}", profile.radio))?,
        quote(&profile.interface)?,
        RADIO_LINES.join("|"),
        NETWORK_LINES.join("|"),
    );
    let answer = remote
        .run(&script)
        .map_err(|_| "the router did not say what it runs".to_owned())?;
    let mut lines = Vec::new();
    for line in answer.lines() {
        let known = |name: &str| {
            name == "found"
                || name == PASSWORD_IDENTIFIER
                || RADIO_LINES.contains(&name)
                || NETWORK_LINES.contains(&name)
        };
        match line.split_once('=') {
            Some((name, value)) if known(name) => lines.push((name, value.trim())),
            Some(_) | None => {
                return Err("the router's answer on what it runs is of no known form".to_owned());
            }
        }
    }
    let line = |name: &str| {
        let mut found = lines.iter().filter(|(line, _)| *line == name);
        found.next_back().map(|(_, value)| *value)
    };
    if line("found").is_none() {
        return Err("the router runs no such access point".to_owned());
    }
    let words = words(joined);
    let (heeds, forced) = coexisting(coexistence);
    let interval = match coexistence {
        RouterCoexistence::Ignored => "0".to_owned(),
        RouterCoexistence::Heeded { scan_seconds } => scan_seconds.to_string(),
    };
    // A line that is not there is the program's default, 0.
    for (name, wanted) in [
        ("ieee80211n", profile.channel.ieee80211n()),
        ("ieee80211ax", profile.channel.ieee80211ax()),
        ("ht_coex", heeds),
        ("noscan", forced),
        (SCAN_INTERVAL, interval.as_str()),
        (SET, if profile.told.is_some() { "1" } else { "0" }),
        ("wpa", "2"),
        ("wpa_pairwise", "CCMP"),
        ("ieee80211w", words.protection),
    ] {
        let runs = line(name).unwrap_or("0");
        // `ht_coex` is written with the words of HT, which a network without it has none of.
        let of_ht = name == "ht_coex" && line("ieee80211n").unwrap_or("0") == "0";
        if runs != wanted && !of_ht {
            return Err(format!(
                "the router runs {name}={runs}, not the profile's {wanted}"
            ));
        }
    }
    // Of an HE network it is there, all zeroes too: without it the program demands a set of its own.
    let demands = line(HE_BASIC_SET);
    if demands != profile.channel.he_basic_set() {
        return Err(format!(
            "the router demands the HE set {demands:?}, not the profile's {:?}",
            profile.channel.he_basic_set()
        ));
    }
    let mut offered = line("wpa_key_mgmt")
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>();
    offered.sort_unstable();
    if offered != words.offers {
        return Err(format!(
            "the router's network is joined by {}, not by {}",
            offered.join(" "),
            words.offers.join(" ")
        ));
    }
    if line("rsn_override_key_mgmt").is_some() != (words.overriding != "0") {
        return Err("the router's network differs from the profile in RSN overriding".to_owned());
    }
    let over = says_over(joined).then_some(PERSONAL_OVER);
    if line(TRANSITION_DISABLE) != over {
        return Err("the router's network differs from the profile in its transition".to_owned());
    }
    if line(PASSWORD_IDENTIFIER) != password_identifier.as_deref() {
        return Err(
            "the router's network differs from the profile in its password's identifier".to_owned(),
        );
    }
    if password_identifier.is_some() && line(HASH_TO_ELEMENT) != Some(ALONE) {
        return Err(
            "the router's network has a password with an identifier and not hash to element alone"
                .to_owned(),
        );
    }
    Ok(())
}

/// Hold what the router runs of the told network against `profile`, whose own network was `applied`; nothing where it
/// tells of none.
///
/// # Errors
/// What differs.
pub fn tells(remote: &mut dyn Remote, profile: &Profile, applied: &Applied) -> Result<()> {
    match &profile.told {
        Some(told) => told.runs(remote, &profile.radio, applied.bssid),
        None => Ok(()),
    }
}

/// Take the radio `radio` down, its settings unchanged, and wait until `interface` is gone. `hostapd` tells the
/// stations.
///
/// # Errors
/// The interface is still there.
pub fn stop(remote: &mut dyn Remote, radio: &str, interface: &str) -> Result<()> {
    let gone = format!(
        "if iw dev {} info >/dev/null 2>&1; then echo there; else echo gone; fi",
        quote(interface)?
    );
    remote
        .run(&format!("wifi down {}", quote(radio)?))
        .map_err(step("taking the radio down"))?;
    for _ in 0..SETTLE_ATTEMPTS {
        if remote
            .run(&gone)
            .map_err(step("looking for the AP interface"))?
            .trim()
            == "gone"
        {
            return Ok(());
        }
        remote.pause(SETTLE_PAUSE);
    }
    Err("the router's access point did not stop".to_owned())
}

/// Take `interface` off the air without a word to its stations, as an access point that lost its power: its frames end,
/// and its program does not learn it before. [`start`] has it back.
///
/// # Errors
/// The interface is still up.
pub fn vanish(remote: &mut dyn Remote, interface: &str) -> Result<()> {
    let name = quote(interface)?;
    let stands = remote
        .run(&format!(
            "ip link set dev {name} down && read -r flags < {} && if test $((flags & 1)) = 0; then echo gone; else echo there; fi",
            quote(&format!("/sys/class/net/{interface}/flags"))?
        ))
        .map_err(step("taking the AP interface down"))?;
    match stands.trim() {
        "gone" => Ok(()),
        _ => Err("the router's access point did not vanish".to_owned()),
    }
}

/// Bring it up again, one that vanished among it, and wait until `interface` is an access point on the channel of the settings.
///
/// # Errors
/// No profile is applied, or it did not come.
pub fn start(
    remote: &mut dyn Remote,
    radio: &str,
    ap_section: &str,
    interface: &str,
) -> Result<()> {
    let applied = remote
        .run(&format!(
            "echo \"$(uci -q get {}) $(uci -q get {})\"",
            quote(&format!("wireless.{ap_section}.disabled"))?,
            quote(&format!("wireless.{radio}.channel"))?
        ))
        .map_err(step("reading the applied profile"))?;
    let Some(("0", channel)) = applied.trim().split_once(' ') else {
        return Err("no station profile is applied: there is nothing to start".to_owned());
    };
    let channel = channel
        .parse::<u8>()
        .map_err(|_| "the applied profile's channel is no number".to_owned())?;
    remote
        .run(&format!(
            "wifi up {} && {{ ip link set dev {} up 2>/dev/null || true; }}",
            quote(radio)?,
            quote(interface)?
        ))
        .map_err(step("bringing the radio up"))?;
    let script = iw_script(interface)?;
    for _ in 0..SETTLE_ATTEMPTS {
        // An interface that is not there yet is no answer, and is asked for again.
        if let Ok(text) = remote.run(&script)
            && let Ok(info) = parse_iw_info(&text, "")
            && info.ap
            && info.on.channel().primary() == channel
        {
            return Ok(());
        }
        remote.pause(SETTLE_PAUSE);
    }
    Err("the router's access point did not start".to_owned())
}

/// Step 6: the AP interface, filtered on the router to the lines read.
fn iw_script(interface: &str) -> Result<String> {
    Ok(format!(
        "info=$(iw dev {} info) && printf '%s\\n' \"$info\" | grep -E \
         '^[[:space:]]*(addr|ssid|type|channel) '",
        quote(interface)?
    ))
}

/// The country whose letters [`plan`] shows as `<country>`: one no country has.
const PLACEHOLDER: Country = match Country::new(*b"ZZ") {
    Ok(country) => country,
    Err(_) => panic!("two uppercase letters"),
};

/// The remote scripts in order, values as `<placeholders>`: what [`apply`]
/// runs, as the README lists them.
pub fn plan() -> Result<Vec<String>> {
    let profile = Profile {
        radio: "<radio>".to_owned(),
        ap_section: "<ap_section>".to_owned(),
        interface: "<wireless_interface>".to_owned(),
        channel: StationChannel::new(1, RouterFormat::Ht(RouterChannelWidth::Mhz20))?,
        ssid: Zeroizing::new("<ssid>".to_owned()),
        security: Security::Unchanged,
        group_rekey: crate::station_wpa2::GROUP_REKEY,
        forward_host: None,
        told: None,
    };
    Ok(vec![
        CHANGES.to_owned(),
        show_script(),
        regulatory_script(PLACEHOLDER).replace(&letters(PLACEHOLDER), "<country>"),
        profile.channels_script()?,
        profile
            .apply_script()?
            .replace("channel=1", "channel=<channel>"),
        show_script(),
        iw_script(&profile.interface)?,
    ])
}

/// The applied profile: the stand AP's BSSID and channel, and the radio's
/// regulatory country.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Applied {
    pub bssid: Mac,
    pub channel: Ghz2_4Channel,
    /// The radio's UCI `country`.
    pub country: Country,
}

impl Applied {
    /// The one line that may be shown of it.
    pub fn describe(&self) -> String {
        format!(
            "the stand AP {} is on {}",
            self.bssid,
            describe(self.channel)
        )
    }
}

/// Bring the router to `profile` and verify it; the stand AP's BSSID and
/// channel. Run twice, it changes nothing the second time and verifies the
/// same.
pub fn apply(remote: &mut dyn Remote, profile: &Profile) -> Result<Applied> {
    let result = apply_inner(remote, profile);
    if matches!(profile.security, Security::Station { .. }) {
        // A Remote implementation or a corrupt answer may echo its input.
        // No raw error from a credential-setting run crosses this boundary.
        result.map_err(|error| {
            let _hidden = Zeroizing::new(error);
            "router: applying or verifying the station profile failed".to_owned()
        })
    } else {
        result
    }
}

fn apply_inner(remote: &mut dyn Remote, profile: &Profile) -> Result<Applied> {
    let changes = remote
        .run(CHANGES)
        .map_err(step("reading the staged changes"))?;
    refuse_staged_changes(&changes)?;
    let show = show_script();
    let before = Wireless::parse(
        &remote
            .run(&show)
            .map_err(step("reading the wireless configuration"))?,
        &profile.ssid,
    )?;
    let radio = before.check_before(profile)?;
    let country = radio.country()?;
    if let Some(country) = country {
        remote
            .run(&regulatory_script(country))
            .map_err(step("setting the radio's regulatory domain"))?;
    }
    let channels = remote
        .run(&profile.channels_script()?)
        .map_err(step("reading the radio's channels"))?;
    check_channel(&channels, profile.channel.channel(), country)?;
    let previous_network = if profile.station_network() {
        let fingerprint = crate::station::network::prepare(remote)?;
        remote
            .run(&crate::station::network::render(profile.forward_host)?)
            .map_err(step("applying the isolated station network"))?;
        Some(fingerprint)
    } else {
        None
    };
    let _output = Zeroizing::new(
        remote
            .run(&profile.apply_script()?)
            .map_err(step("applying the profile"))?,
    );
    let after = Wireless::parse(
        &remote
            .run(&show)
            .map_err(step("reading the committed configuration"))?,
        &profile.ssid,
    )?;
    after.check_after(profile)?;
    let radio = after.sections(profile)?.0;
    let country = radio.country()?.ok_or_else(|| {
        format!(
            "the router's radio {} has no country: the stand needs a regulatory domain",
            radio.name
        )
    })?;
    let applied = settle(remote, profile, country)?;
    if let Some(before) = previous_network {
        let beside = profile.told.as_ref().map(|_| told::INTERFACE);
        crate::station::network::verify(
            remote,
            (&profile.interface, beside),
            &before,
            profile.forward_host,
        )?;
    }
    Ok(applied)
}

/// An error of the step `what`.
fn step(what: &str) -> impl FnOnce(String) -> String + '_ {
    move |error| format!("router, {what}: {error}")
}

/// Step 6: the AP interface until it runs the profile.
fn settle(remote: &mut dyn Remote, profile: &Profile, country: Country) -> Result<Applied> {
    let script = iw_script(&profile.interface)?;
    let mut last = String::new();
    for attempt in 0..SETTLE_ATTEMPTS {
        if attempt > 0 {
            remote.pause(SETTLE_PAUSE);
        }
        let info = match remote.run(&script) {
            Ok(text) => parse_iw_info(&text, &profile.ssid),
            Err(error) => Err(error),
        };
        match info {
            Ok(info) => match info.mismatch(profile.channel, profile.heeds()) {
                None => {
                    return Ok(Applied {
                        bssid: info.bssid,
                        channel: info.on.channel(),
                        country,
                    });
                }
                Some(reason) => last = reason,
            },
            Err(error) => last = error,
        }
    }
    Err(format!(
        "router, reading the AP interface: it did not come up with the profile within {} s: \
         {last}",
        u64::from(SETTLE_ATTEMPTS - 1) * SETTLE_PAUSE.as_secs()
    ))
}

/// The staged changes as option paths, one per line (the router cut off
/// their values); none is an empty answer.
fn refuse_staged_changes(changes: &str) -> Result<()> {
    let staged = changes
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|path| {
            if path.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(byte, b'.' | b'_' | b'-' | b'+' | b'@' | b'[' | b']')
            }) {
                path.to_owned()
            } else {
                "<unnamed change>".to_owned()
            }
        })
        .collect::<Vec<_>>();
    if staged.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the router has staged, uncommitted wireless changes that the profile's commit would \
         take with it: {}; commit or revert them on the router (`uci revert wireless`)",
        staged.join(", ")
    ))
}

/// One `wireless` section, holding only its [`ALLOWED_OPTIONS`], its SSID
/// only as whether it is the stand's.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Section {
    pub name: String,
    pub kind: String,
    pub options: Vec<(String, String)>,
    pub stand_ssid: bool,
    /// The options read so far, `ssid` included.
    seen: Vec<String>,
}

impl Section {
    fn option(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .find(|(option, _)| option == name)
            .map(|(_, value)| value.as_str())
    }

    /// Its regulatory country; none where it sets none.
    fn country(&self) -> Result<Option<Country>> {
        self.option("country")
            .map(|text| {
                <[u8; 2]>::try_from(text.as_bytes())
                    .ok()
                    .and_then(|code| Country::new(code).ok())
                    .ok_or_else(|| {
                        format!(
                            "the router's radio {} country is not two uppercase letters",
                            self.name
                        )
                    })
            })
            .transpose()
    }

    /// UCI's `disabled` is `1` to disable; absent or `0` is enabled.
    fn enabled(&self) -> bool {
        self.option("disabled") != Some("1")
    }
}

/// The wireless configuration, as the filtered `uci show wireless` prints
/// it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Wireless {
    pub sections: Vec<Section>,
}

/// One `uci show` value: `'…'` with `'\''` for a quote, or a list of such
/// words; `None` when it is not quoted so.
fn uci_value(text: &str) -> Option<Vec<String>> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut in_word = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '\'') => quoted = false,
            (true, c) => current.push(c),
            (false, '\'') => {
                quoted = true;
                in_word = true;
            }
            (false, '\\') if chars.peek() == Some(&'\'') && in_word => {
                chars.next();
                current.push('\'');
            }
            (false, ' ') if in_word => {
                items.push(std::mem::take(&mut current));
                in_word = false;
            }
            _ => return None,
        }
    }
    if quoted {
        return None;
    }
    if in_word {
        items.push(current);
    }
    (!items.is_empty()).then_some(items)
}

/// A UCI section name as `uci show` prints it: neither `.` nor `=`.
fn shown_section(name: &str) -> bool {
    !name.is_empty() && !name.contains(['.', '='])
}

impl Wireless {
    /// `text`, the filtered `uci show wireless`; `ssid` is the stand's. A
    /// line outside the allowlist, which the router should have kept, is
    /// refused; a line is named by its number, never quoted.
    pub fn parse(text: &str, ssid: &str) -> Result<Self> {
        let mut wireless = Self::default();
        for (number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let outside = || {
                format!(
                    "the wireless configuration's line {} is outside the allowlist (the \
                     router's filter let it through)",
                    number + 1
                )
            };
            let (path, value) = line.split_once('=').ok_or_else(outside)?;
            let path = path.strip_prefix("wireless.").ok_or_else(outside)?;
            match path.split_once('.') {
                None => {
                    if !shown_section(path) || !ALLOWED_TYPES.contains(&value) {
                        return Err(outside());
                    }
                    wireless.sections.push(Section {
                        name: path.to_owned(),
                        kind: value.to_owned(),
                        ..Section::default()
                    });
                }
                Some((name, option)) => {
                    if !shown_section(name) || !ALLOWED_OPTIONS.contains(&option) {
                        return Err(outside());
                    }
                    let mut items = uci_value(value).ok_or_else(|| {
                        format!(
                            "the wireless configuration's line {} holds no quoted value",
                            number + 1
                        )
                    })?;
                    // An allowed option of a section of another type, which
                    // the filter dropped.
                    let Some(section) = wireless
                        .sections
                        .iter_mut()
                        .rev()
                        .find(|section| section.name == name)
                    else {
                        continue;
                    };
                    if section.seen.iter().any(|seen| seen == option) {
                        return Err(format!(
                            "the wireless configuration's line {} repeats {name}.{option}",
                            number + 1
                        ));
                    }
                    section.seen.push(option.to_owned());
                    if option == "ssid" {
                        section.stand_ssid = items.as_slice() == [ssid];
                        continue;
                    }
                    if items.len() != 1 {
                        return Err(format!(
                            "the wireless configuration's {name}.{option} is a list, not one \
                             value"
                        ));
                    }
                    section.options.push((option.to_owned(), items.remove(0)));
                }
            }
        }
        Ok(wireless)
    }

    fn section(&self, name: &str) -> Option<&Section> {
        self.sections.iter().find(|section| section.name == name)
    }

    /// The radio and the AP section, as the profile needs them.
    fn sections(&self, profile: &Profile) -> Result<(&Section, &Section)> {
        let radio = self
            .section(&profile.radio)
            .filter(|section| section.kind == "wifi-device")
            .ok_or_else(|| format!("the router has no wifi-device section {}", profile.radio))?;
        let ap = self
            .section(&profile.ap_section)
            .filter(|section| section.kind == "wifi-iface")
            .ok_or_else(|| {
                format!(
                    "the router has no wifi-iface section {}",
                    profile.ap_section
                )
            })?;
        if ap.option("device") != Some(profile.radio.as_str()) {
            return Err(format!(
                "wifi-iface {} belongs to another radio than {}",
                profile.ap_section, profile.radio
            ));
        }
        if ap.option("mode") != Some("ap") {
            return Err(format!(
                "wifi-iface {} is not in mode ap",
                profile.ap_section
            ));
        }
        let band = matches!(
            (radio.option("band"), radio.option("hwmode")),
            (Some("2g"), _) | (None, Some("11b" | "11g"))
        );
        if !band {
            return Err(format!(
                "wifi-device {} is not a 2.4 GHz radio (band 2g)",
                profile.radio
            ));
        }
        Ok((radio, ap))
    }

    /// The other enabled `wifi-iface` sections of the radio with the
    /// stand's SSID, by name.
    fn others_with_ssid(&self, profile: &Profile) -> Vec<&str> {
        self.sections
            .iter()
            .filter(|section| {
                section.kind == "wifi-iface"
                    && section.name != profile.ap_section
                    && section.option("device") == Some(profile.radio.as_str())
                    && section.enabled()
                    && section.stand_ssid
            })
            .map(|section| section.name.as_str())
            .collect()
    }

    fn refuse_others(&self, profile: &Profile) -> Result<()> {
        let others = self.others_with_ssid(profile);
        if others.is_empty() {
            return Ok(());
        }
        Err(format!(
            "other enabled wifi-iface sections of {} carry the stand's SSID: {}; the stand \
             must be the only one (they are left as they are)",
            profile.radio,
            others.join(", ")
        ))
    }

    /// Step 2: the sections fit the profile; the radio.
    fn check_before(&self, profile: &Profile) -> Result<&Section> {
        let (radio, _) = self.sections(profile)?;
        self.refuse_others(profile)?;
        Ok(radio)
    }

    /// Step 5: the committed profile.
    fn check_after(&self, profile: &Profile) -> Result<()> {
        let (radio, ap) = self.sections(profile)?;
        let channel = profile.primary().to_string();
        let beacon_int = BEACON_INTERVAL.units().get().to_string();
        for (section, option, wanted) in [
            (radio, "channel", channel.as_str()),
            (radio, "htmode", profile.htmode()),
            (radio, "beacon_int", beacon_int.as_str()),
            (radio, "disabled", "0"),
            (ap, "disabled", "0"),
            (ap, "hidden", "0"),
        ] {
            if section.option(option) != Some(wanted) {
                return Err(format!(
                    "the committed {}.{option} is {}, not the profile's {wanted}",
                    section.name,
                    section.option(option).unwrap_or("unset")
                ));
            }
        }
        if !ap.stand_ssid {
            return Err(format!(
                "the committed {}.ssid is not the stand's SSID",
                ap.name
            ));
        }
        if let Security::Station {
            joined,
            coexistence,
            ..
        } = profile.security
        {
            let words = words(joined);
            let (heeds, forced) = coexisting(coexistence);
            let rekey = profile.group_rekey.as_secs().to_string();
            for (section, option, wanted) in [
                (ap, "encryption", words.encryption),
                (ap, "ieee80211r", "0"),
                (ap, "ieee80211w", words.protection),
                (ap, "rsn_override", words.overriding),
                (ap, "wpa_group_rekey", rekey.as_str()),
                (radio, "ieee80211ax", profile.channel.ieee80211ax()),
                (radio, "ht_coex", heeds),
                (radio, "noscan", forced),
            ] {
                if section.option(option) != Some(wanted) {
                    return Err(format!(
                        "the committed {}.{option} is not the station profile's",
                        section.name
                    ));
                }
            }
        }
        self.refuse_others(profile)
    }
}

/// `* <MHz>[.0] MHz [<channel>] (…)` of `iw phy <phy> info`: the channel
/// and the rest of the line, which carries `disabled` or `no IR`.
fn phy_channel(line: &str) -> Option<(u8, Frequency, &str)> {
    let rest = line.trim().strip_prefix("* ")?;
    let (frequency, rest) = rest.split_once(" MHz [")?;
    let frequency = frequency
        .strip_suffix(".0")
        .unwrap_or(frequency)
        .parse()
        .ok()
        .map(Frequency::from_mhz)?;
    let (channel, rest) = rest.split_once(']')?;
    Some((channel.parse().ok()?, frequency, rest))
}

/// Step 3: `channel` is offered by the radio's PHY (`text`, its frequency
/// lines) at 2.4 GHz and the regulatory domain allows an AP on it.
/// `country` is the radio's UCI `country`, for the message only.
pub fn check_channel(text: &str, channel: Ghz2_4Channel, country: Option<Country>) -> Result<()> {
    let domain = || {
        country.map_or_else(
            || "the radio's regulatory domain (no country set)".to_owned(),
            |country| {
                format!(
                    "the radio's regulatory domain (country {})",
                    letters(country)
                )
            },
        )
    };
    let (channel, frequency) = (channel.primary(), channel.primary_frequency());
    let mut found = None;
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parsed = phy_channel(line).ok_or_else(|| {
            format!(
                "the radio's channel list's line {} is outside the allowlist",
                number + 1
            )
        })?;
        if parsed.0 == channel && parsed.1 == frequency {
            found = Some(parsed.2);
        }
    }
    let flags = found.ok_or_else(|| format!("the radio does not offer channel {channel}"))?;
    if flags.contains("disabled") {
        return Err(format!("{} disables channel {channel}", domain()));
    }
    if flags.contains("no IR") {
        return Err(format!(
            "{} forbids initiating radiation (no IR) on channel {channel}: no AP there",
            domain()
        ));
    }
    Ok(())
}

/// What `iw dev <interface> info` says of the AP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IwInfo {
    pub bssid: Mac,
    /// The channel it is on.
    pub on: Tuned,
    pub ap: bool,
    /// Whether its `ssid` line is the stand's SSID.
    pub stand_ssid: bool,
}

impl IwInfo {
    /// Why it is not yet the profile's access point on `wanted`.
    ///
    /// One that heeds others may be 20 MHz wide where it was to be 40: it looks for them before it comes up, and
    /// narrows for them later.
    fn mismatch(&self, wanted: StationChannel, heeds: bool) -> Option<String> {
        let channel = wanted.channel();
        let narrowed = heeds
            && Ghz2_4Channel::mhz20(channel.primary())
                .is_ok_and(|narrow| self.on == Tuned::On(narrow));
        if !self.ap {
            Some("the interface is not of type AP".to_owned())
        } else if self.on.channel().primary() != channel.primary() {
            Some(format!(
                "the AP is on channel {}, the profile's is {}",
                self.on.channel().primary(),
                channel.primary()
            ))
        } else if self.on != wanted.tuned() && !narrowed {
            Some(format!(
                "the AP is {:?}, not the profile's {}",
                self.on,
                wanted.htmode()
            ))
        } else if !self.stand_ssid {
            Some("the AP does not carry the stand's SSID".to_owned())
        } else {
            None
        }
    }
}

/// An SSID as `iw` prints it: `\xHH` for a byte it does not print.
fn iw_ssid(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut ssid = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\' {
            let hex = bytes.get(index + 1..index + 4)?;
            if hex.first() != Some(&b'x') {
                return None;
            }
            let digits = std::str::from_utf8(hex.get(1..)?).ok()?;
            ssid.push(u8::from_str_radix(digits, 16).ok()?);
            index += 4;
        } else {
            ssid.push(byte);
            index += 1;
        }
    }
    Some(ssid)
}

/// What the filtered `iw dev <interface> info` printed; `ssid` is the
/// stand's. Only `addr`, `type`, `ssid` and `channel` lines are allowed;
/// nothing of the text is quoted in an error.
pub fn parse_iw_info(text: &str, ssid: &str) -> Result<IwInfo> {
    let mut bssid = None;
    let mut channel = None;
    let mut ap = false;
    let mut stand_ssid = false;
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "addr" => {
                let address =
                    Mac::parse(rest).ok_or("iw: the addr line holds no unicast MAC address")?;
                if bssid.replace(address).is_some() {
                    return Err("iw: two addr lines".to_owned());
                }
            }
            "channel" => {
                let parsed = Tuned::read(rest)
                    .ok_or("iw: the channel line is not `channel <1..13> (<MHz> MHz), width: …`")?;
                if channel.replace(parsed).is_some() {
                    return Err("iw: two channel lines".to_owned());
                }
            }
            "type" => ap = rest == "AP",
            "ssid" => stand_ssid = iw_ssid(rest).is_some_and(|bytes| bytes == ssid.as_bytes()),
            _ => {
                return Err(format!(
                    "iw: line {} is outside the allowlist (the router's filter let it through)",
                    number + 1
                ));
            }
        }
    }
    let bssid = bssid.ok_or("iw: no addr line")?;
    let on = channel.ok_or("iw: no channel line (is the AP up?)")?;
    Ok(IwInfo {
        bssid,
        on,
        ap,
        stand_ssid,
    })
}

#[cfg(test)]
mod tests;
