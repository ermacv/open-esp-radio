//! A second network of the radio, of which the first one's beacons tell: a set of two BSSIDs (IEEE Std 802.11-2024,
//! 11.1.3.8).
//!
//! It is a section of our own, [`SECTION`], and the radio's `mbssid`. They come by one commit and go by one, so a run that
//! was cut leaves both or none, and the section says whose the radio's word is.
//!
//! SOURCE: OpenWrt 25.12, `wifi-scripts`, `hostapd.uc:556` writes `mbssid` of a radio with 802.11ax alone, and
//! `mac80211.sh:214` counts the interfaces in the order of their sections; `hostapd`, `src/ap/hostapd.c`,
//! `hostapd_mbssid_get_tx_bss`: the first network of the program's file sends the beacons for all. A section that is made
//! stands behind the others.

use zeroize::Zeroizing;

use oer_lab_capture::quote;
use oer_lab_records::router::{RouterSecurity, RouterToldNetwork};

use super::{
    Remote, Result, SETTLE_ATTEMPTS, SETTLE_PAUSE, passphrase_fits, ssid_fits, step, words,
};
use crate::mac::Mac;

/// Our section, and the name of its interface.
pub(super) const SECTION: &str = "oer_told";
pub(super) const INTERFACE: &str = "oer-told";

/// The network of which the profile's tells.
pub(super) struct Told {
    ssid: Zeroizing<String>,
    passphrase: Zeroizing<String>,
    security: RouterSecurity,
}

impl Told {
    /// # Errors
    /// Its name or its passphrase is none.
    pub(super) fn new(network: &RouterToldNetwork) -> Result<Self> {
        ssid_fits(&network.ssid)?;
        passphrase_fits(&network.passphrase)?;
        Ok(Self {
            ssid: Zeroizing::new(network.ssid.clone()),
            passphrase: Zeroizing::new(network.passphrase.clone()),
            security: network.security,
        })
    }

    /// The lines of `uci batch`: the section, and the key, which no command names.
    pub(super) fn batch(&self) -> Result<Zeroizing<String>> {
        let key = Zeroizing::new(quote(&self.passphrase)?);
        Ok(Zeroizing::new(format!(
            "set wireless.{SECTION}=wifi-iface\nset wireless.{SECTION}.key={}\n",
            key.as_str()
        )))
    }

    /// Each setting of it and of `radio`, for `uci set`. Its group key is renewed each `rekey` seconds.
    pub(super) fn settings(&self, radio: &str, rekey: u64) -> Zeroizing<Vec<String>> {
        let words = words(self.security);
        let mut settings = Zeroizing::new(vec![format!("wireless.{radio}.mbssid=1")]);
        for (option, value) in [
            ("device", radio),
            ("mode", "ap"),
            ("ifname", INTERFACE),
            ("network", crate::station::network::NAME),
            ("ssid", &self.ssid),
            ("disabled", "0"),
            ("hidden", "0"),
            ("isolate", "1"),
            ("encryption", words.encryption),
            ("ieee80211r", "0"),
            ("ieee80211w", words.protection),
            ("rsn_override", words.overriding),
            ("wpa_group_rekey", &rekey.to_string()),
        ] {
            settings.push(format!("wireless.{SECTION}.{option}={value}"));
        }
        settings
    }

    /// Hold what the router runs against it: the program has it by its security, and its BSSID is the next one of the set
    /// of two behind `first`.
    ///
    /// # Errors
    /// What differs.
    pub(super) fn runs(&self, remote: &mut dyn Remote, radio: &str, first: Mac) -> Result<()> {
        let script = format!(
            "set +x\nset -e\nphy=$(ubus call iwinfo phyname {} | jsonfilter -e '@.phyname')\n\
             case \"$phy\" in phy[0-9]*) ;; *) exit 1;; esac\n\
             awk -F= '$1==\"interface\" || $1==\"bss\" {{selected=($2==\"{INTERFACE}\")}}\n\
             $1==\"mbssid\" {{print}}\n\
             selected && $1 ~ /^(ieee80211w|wpa_key_mgmt|rsn_override_key_mgmt)$/ {{print}}' \
             \"/var/run/hostapd-$phy.conf\"\n\
             iw dev {INTERFACE} info | sed -n 's/^[[:space:]]*addr /addr=/p'",
            quote(&format!("{{\"section\":\"{radio}\"}}"))?,
        );
        let words = words(self.security);
        let mut last = String::new();
        for attempt in 0..SETTLE_ATTEMPTS {
            if attempt > 0 {
                remote.pause(SETTLE_PAUSE);
            }
            match remote.run(&script) {
                Ok(answer) => match holds(&answer, &words, first) {
                    Ok(()) => return Ok(()),
                    Err(why) => last = why,
                },
                Err(_) => "the router did not say what it runs".clone_into(&mut last),
            }
        }
        Err(format!("the told network: {last}"))
    }
}

fn holds(answer: &str, words: &super::Words, first: Mac) -> Result<()> {
    let line = |name: &str| {
        let mut all = answer.lines().filter_map(|line| line.split_once('='));
        all.rfind(|(said, _)| *said == name).map(|(_, value)| value)
    };
    for (name, wanted) in [("mbssid", "1"), ("ieee80211w", words.protection)] {
        let runs = line(name).unwrap_or("0");
        if runs != wanted {
            return Err(format!("the router runs {name}={runs}, not {wanted}"));
        }
    }
    let mut offered = line("wpa_key_mgmt")
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>();
    offered.sort_unstable();
    if offered != words.offers {
        return Err(format!("it is joined by {}", offered.join(" ")));
    }
    if line("rsn_override_key_mgmt").is_some() != (words.overriding != "0") {
        return Err("it differs in RSN overriding".to_owned());
    }
    let own = line("addr")
        .and_then(Mac::parse)
        .ok_or("it has no address")?;
    let (first, own) = (first.octets(), own.octets());
    // Of two the indices are the last bit apart.
    let differ = first.iter().zip(own).map(|(one, other)| one ^ other);
    if !differ.eq([0, 0, 0, 0, 0, 1]) {
        return Err("its address is not the next of the set".to_owned());
    }
    Ok(())
}

/// Shell that takes the section away with the radio's word, where it is there.
pub(super) fn away(radio: &str) -> Result<String> {
    Ok(format!(
        "if uci -q get wireless.{SECTION} >/dev/null; then uci delete wireless.{SECTION}; \
         {{ uci -q delete {} || true; }}; fi",
        quote(&format!("wireless.{radio}.mbssid"))?
    ))
}

/// The told network of the applied profile ends, and the profile's own goes on.
///
/// # Errors
/// There is none, or its interface stays.
pub fn end(remote: &mut dyn Remote) -> Result<()> {
    remote
        .run(&format!(
            "set -e\ntest \"$(uci -q get wireless.{SECTION}.disabled)\" = 0\nuci set wireless.{SECTION}.disabled=1\n\
             uci commit wireless\nwifi reload\n"
        ))
        .map_err(step("ending the told network"))?;
    for _ in 0..SETTLE_ATTEMPTS {
        let there = remote
            .run(&format!(
                "if iw dev {INTERFACE} info >/dev/null 2>&1; then echo there; else echo gone; fi"
            ))
            .map_err(step("looking for the told interface"))?;
        if there.trim() == "gone" {
            return Ok(());
        }
        remote.pause(SETTLE_PAUSE);
    }
    Err("the told network did not end".to_owned())
}
