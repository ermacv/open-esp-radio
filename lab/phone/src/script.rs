//! What the phone's shell is given to run. Each script takes its values from
//! [`Name`] and [`Passphrase`] alone, whose characters mean nothing to a shell,
//! and gives none of its commands the script's own input.

use std::net::Ipv4Addr;

use oer_lab_records::router::EchoCount;

use crate::Result;

/// The name of a network of ours: 1 to 32 letters, digits, `-` and `_`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Name(String);

impl Name {
    /// # Errors
    /// `text` is no such name.
    pub fn new(text: &str) -> Result<Self> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        if (1..=32).contains(&text.len()) && text.bytes().all(plain) {
            Ok(Self(text.to_owned()))
        } else {
            Err(
                "a network that the phone joins has a name of 1 to 32 letters, digits, \
                 `-` and `_`"
                    .to_owned(),
            )
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Its passphrase: 8 to 63 letters and digits. It is shown nowhere.
#[derive(Clone, Eq, PartialEq)]
pub struct Passphrase(String);

impl Passphrase {
    /// # Errors
    /// `text` is no such passphrase.
    pub fn new(text: &str) -> Result<Self> {
        if (8..=63).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            Ok(Self(text.to_owned()))
        } else {
            Err("a passphrase that the phone types has 8 to 63 letters and digits".to_owned())
        }
    }
}

impl core::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("<hidden>")
    }
}

/// Where the phone's Wi-Fi is: `off`, `nowhere`, `another`, or `ours NAME` with the
/// link's fields, a line each. The state's own text, with the name and the
/// addresses of whatever the phone is joined to, stays in the phone's shell.
pub fn state(ours: &[Name]) -> String {
    let mut arms = String::new();
    for Name(name) in ours {
        arms.push_str(&format!(
            "'WifiInfo: SSID: \"{name}\", '*) echo 'ours {name}'; \
             printf '%s\\n' \"$l\" | tr ',' '\\n' | sed 's/^ *//' \
             | grep -E '^(IP|Security type|Supplicant state|Frequency): ';;\n"
        ));
    }
    format!(
        "s=$(cmd wifi status </dev/null 2>/dev/null) || exit 3\n\
         case \"$s\" in *'Wifi is disabled'*) echo off; exit 0;; esac\n\
         l=$(printf '%s\\n' \"$s\" | grep '^WifiInfo: ' | head -n 1)\n\
         case \"$l\" in\n\
         {arms}\
         *'Supplicant state: COMPLETED'*) echo another;;\n\
         *) echo nowhere;;\n\
         esac\n\
         exit 0\n"
    )
}

/// The code of the country whose rules its Wi-Fi goes by, and nothing else of what the command prints.
pub const COUNTRY: &str = "s=$(cmd wifi get-country-code </dev/null 2>/dev/null) || exit 3\n\
     printf '%s\\n' \"$s\" | sed -n -E 's/^.*[^A-Za-z0-9]([A-Z0-9]{2})[^A-Za-z0-9]*$/\\1/p' | head -n 1\n\
     exit 0\n";

/// Where the phone's radio hears the network `name`: its megahertz and its level, a line for each of its access points. The
/// scan names every network around, and stays in the phone's shell. It exits with 5 where the scan was refused, and with 3
/// where its results were.
pub fn hears(Name(name): &Name) -> String {
    format!(
        "cmd wifi start-scan </dev/null >/dev/null 2>&1 || exit 5\n\
         sleep 6\n\
         s=$(cmd wifi list-scan-results </dev/null 2>/dev/null) || exit 3\n\
         printf '%s\\n' \"$s\" | sed -n -E 's/^ *[0-9A-Fa-f:]{{17}} +([0-9]+) +(-[0-9]+)[^ ]* +[^ ]+ +{name} +\\[.*$/\\1 \\2/p'\n\
         exit 0\n"
    )
}

pub const WIFI_OFF: &str =
    "cmd wifi set-wifi-enabled disabled </dev/null >/dev/null 2>&1 || exit 3\n";
pub const WIFI_ON: &str =
    "cmd wifi set-wifi-enabled enabled </dev/null >/dev/null 2>&1 || exit 3\n";

/// How a network of ours is joined, in the words of the phone's command.
#[derive(Clone, Copy, Debug)]
pub enum Key<'a> {
    Open,
    Wpa2(&'a Passphrase),
    Wpa3(&'a Passphrase),
}

/// Offer the network `name` to the phone, which joins it by itself where it is allowed to take what the shell offers, and have its
/// radio look for it.
///
/// SOURCE: Android 13, `cmd wifi help`.
pub fn offer(Name(name): &Name, key: Key<'_>) -> String {
    let by = match key {
        Key::Open => "open".to_owned(),
        Key::Wpa2(Passphrase(passphrase)) => format!("wpa2 {passphrase}"),
        Key::Wpa3(Passphrase(passphrase)) => format!("wpa3 {passphrase}"),
    };
    format!("cmd wifi add-suggestion {name} {by} </dev/null >/dev/null 2>&1 || exit 3\n{LOOKS}")
}

/// Have its radio look for networks. One that looked a moment ago may refuse.
pub const LOOKS: &str = "cmd wifi start-scan </dev/null >/dev/null 2>&1\nexit 0\n";

/// Whether the network `name` is among those that the shell offers: `offered`, or nothing.
pub fn offered(Name(name): &Name) -> String {
    format!(
        "s=$(cmd wifi list-suggestions </dev/null 2>/dev/null) || exit 3\n\
         printf '%s\\n' \"$s\" | sed -n -E 's/^{name} +.*$/offered/p' | head -n 1\n\
         exit 0\n"
    )
}

/// Take the offer of the network `name` back: the phone leaves it at once.
pub fn withdraw(Name(name): &Name) -> String {
    format!("cmd wifi remove-suggestion {name} </dev/null >/dev/null 2>&1\nexit 0\n")
}

/// A ping that lost some exits with 1, and says so.
pub fn ping(address: Ipv4Addr, count: EchoCount) -> String {
    format!(
        "ping -n -c {} -i 1 -W 2 {address} </dev/null 2>/dev/null\n\
         [ $? -le 1 ] || exit 3\n\
         exit 0\n",
        count.get()
    )
}

/// The address by which the phone's system pings `name` of the local network, and nothing else of what the command prints:
/// nothing, where it knows no such host.
pub fn find(Name(name): &Name) -> String {
    format!(
        "s=$(ping -c 1 -W 2 {name}.local </dev/null 2>/dev/null)\n\
         printf '%s\\n' \"$s\" | sed -n -E 's/^PING [^ ]+ \\(([0-9.]+)\\).*$/\\1/p' | head -n 1\n\
         exit 0\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_a_shell_would_read_is_no_name_and_no_passphrase() {
        for text in [
            "",
            "a b",
            "a'b",
            "a\"b",
            "$(x)",
            "a;b",
            "a\nb",
            "é",
            &"x".repeat(33),
        ] {
            assert!(Name::new(text).is_err(), "{text:?}");
        }
        assert_eq!(Name::new("oer-phone_1a").unwrap().as_str(), "oer-phone_1a");
        for text in ["", "1234567", "1234 5678", "1234567'", &"x".repeat(64)] {
            let refused = Passphrase::new(text).unwrap_err();
            assert!(text.is_empty() || !refused.contains(text), "{refused}");
        }
        let kept = Passphrase::new("0123456789").unwrap();
        assert!(!format!("{kept:?}").contains("0123"));
    }

    /// The octets that leave the phone are those that the last command of a line of its prints: each such
    /// line of the scripts that read ends in a filter of its own.
    #[test]
    fn a_script_prints_nothing_of_the_state_or_a_list_unfiltered() {
        let name = Name::new("ours").unwrap();
        let state = state(std::slice::from_ref(&name));
        assert!(!state.contains("MAC") && !state.contains("BSSID"));
        assert_eq!(state.matches("printf '%s\\n' \"$l\"").count(), 1);
        assert!(state.contains("'WifiInfo: SSID: \"ours\", '*)"), "{state}");
        let offered = offered(&name);
        assert_eq!(offered.matches("\"$s\"").count(), 1);
        assert!(
            offered.contains("\"$s\" | sed -n -E 's/^ours +.*$/offered/p'"),
            "{offered}"
        );
        let hears = hears(&name);
        assert_eq!(hears.matches("\"$s\"").count(), 1);
        assert!(
            hears.contains("\"$s\" | sed -n -E ") && hears.contains(" +ours +\\["),
            "{hears}"
        );
    }

    #[test]
    fn a_network_is_offered_by_the_way_that_it_has() {
        let (name, key) = (
            Name::new("ours").unwrap(),
            Passphrase::new("12345678").unwrap(),
        );
        for (by, says) in [
            (Key::Open, " ours open </dev/null"),
            (Key::Wpa2(&key), " ours wpa2 12345678 </dev/null"),
            (Key::Wpa3(&key), " ours wpa3 12345678 </dev/null"),
        ] {
            let script = offer(&name, by);
            assert!(script.contains(says), "{script}");
            assert!(!format!("{by:?}").contains("1234"));
        }
    }

    #[test]
    fn no_command_of_a_script_takes_the_script_s_own_input() {
        let name = Name::new("ours").unwrap();
        for script in [
            state(std::slice::from_ref(&name)),
            offer(&name, Key::Open),
            offered(&name),
            withdraw(&name),
            LOOKS.to_owned(),
            hears(&name),
            WIFI_OFF.to_owned(),
            WIFI_ON.to_owned(),
            COUNTRY.to_owned(),
            ping(Ipv4Addr::LOCALHOST, EchoCount::Ten),
        ] {
            for line in script.lines() {
                if ["cmd ", "ping "]
                    .iter()
                    .any(|command| line.starts_with(command))
                {
                    assert!(line.contains("</dev/null"), "{line}");
                }
            }
        }
    }
}
