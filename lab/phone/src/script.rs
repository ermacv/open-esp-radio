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

/// A place on the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spot {
    pub x: u16,
    pub y: u16,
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

/// Bring the Wi-Fi settings to the front of the lit screen, anew: a page of theirs that somebody opened, and a window over them, go
/// with the activities that had them.
pub const SETTINGS: &str = "input keyevent KEYCODE_WAKEUP </dev/null\n\
     am start -f 0x10008000 -a android.settings.WIFI_SETTINGS </dev/null >/dev/null 2>&1 || exit 3\n";

/// The packages that the Wi-Fi settings and their dialogs are of.
const PACKAGES: &str = "com\\.android\\.settings|com\\.oplus\\.wirelesssettings";

/// The title of their dialog that says that a network refused the phone, in the language of the one phone.
///
/// SOURCE: the phone's owner read it out on 2027-01-01.
const REFUSED: &str = "Соединение не установлено";

/// The names that the stand gives the networks that the phone joins, by a scenario and by `cargo stand phone check`:
/// nobody else's network has one.
const STANDS: &str = "oer-(hil|phone|laptop)-[0-9a-f]{8}";

/// What of the Wi-Fi settings is on the screen: `elsewhere`, or `settings` and a
/// line for each thing sought: `row`, the network `name`; `named`, any text with that name in it,
/// which is how a dialog says whose it is; `key`, where its
/// passphrase goes; `join`, the dialog's button; `list`, what scrolls; `refusal`, the title of the dialog that says
/// that a network refused the phone; `ours`, any text with a name of the stand's networks in it, of this run or of one
/// before: each with its bounds. The screen is lit first: it goes dark by itself, and the shell may not
/// change the setting that would keep it lit. The screen's own text is a file on the phone for that long, and
/// what is in front is not looked into when it is not the settings.
pub fn look(Name(name): &Name) -> String {
    let find = |what: &str, mark: &str| {
        format!(
            "tr '>' '\\n' <\"$f\" | grep -F '{mark}' \
             | sed -n -E 's/.*bounds=\"(\\[[0-9]+,[0-9]+\\]\\[[0-9]+,[0-9]+\\])\".*/{what} \\1/p'\n"
        )
    };
    // Not beside another letter of a name: `oer-1` is not in `oer-12`. Anywhere in the node: a text that has a
    // quotation mark in it, as `Password for "NAME"`, stands between apostrophes.
    let named = format!(
        "tr '>' '\\n' <\"$f\" | grep -E '[^A-Za-z0-9_-]{name}[^A-Za-z0-9_-]' \
         | sed -n -E 's/.*bounds=\"(\\[[0-9]+,[0-9]+\\]\\[[0-9]+,[0-9]+\\])\".*/named \\1/p'\n"
    );
    let ours = format!(
        "tr '>' '\\n' <\"$f\" | grep -E '[^A-Za-z0-9_-]{STANDS}[^A-Za-z0-9_-]' \
         | sed -n -E 's/.*bounds=\"(\\[[0-9]+,[0-9]+\\]\\[[0-9]+,[0-9]+\\])\".*/ours \\1/p'\n"
    );
    format!(
        "input keyevent KEYCODE_WAKEUP </dev/null\n\
         f=/data/local/tmp/oer-screen.xml\n\
         trap 'rm -f \"$f\"' EXIT\n\
         uiautomator dump \"$f\" </dev/null >/dev/null 2>&1 || exit 4\n\
         grep -q -E 'package=\"({PACKAGES})\"' \"$f\" || {{ echo elsewhere; exit 0; }}\n\
         echo settings\n\
         {}{}{}{}{}{}{}\
         exit 0\n",
        find("row", &format!(" text=\"{name}\"")),
        named,
        find("key", " password=\"true\""),
        find("join", " resource-id=\"android:id/button1\""),
        find("list", " scrollable=\"true\""),
        find("refusal", &format!(" text=\"{REFUSED}\"")),
        ours,
    )
}

pub fn tap(Spot { x, y }: Spot) -> String {
    format!("input tap {x} {y} </dev/null\n")
}

/// Draw the list up from `from` to `to`.
pub fn draw(from: Spot, to: Spot) -> String {
    format!(
        "input swipe {} {} {} {} 400 </dev/null\n",
        from.x, from.y, to.x, to.y
    )
}

pub fn typed(Passphrase(passphrase): &Passphrase) -> String {
    format!("input text {passphrase} </dev/null\n")
}

pub const BACK: &str = "input keyevent KEYCODE_BACK </dev/null\n";

pub const ENTER: &str = "input keyevent KEYCODE_ENTER </dev/null\n";

/// The number under which the phone has saved the network `name`, a line where it has.
/// The list names every network that the phone knows, and stays in its shell.
pub fn saved(Name(name): &Name) -> String {
    format!(
        "s=$(cmd wifi list-networks </dev/null 2>/dev/null) || exit 3\n\
         printf '%s\\n' \"$s\" | sed -n -E 's/^([0-9]+) +{name} +[^ ]+ *$/\\1/p' | sort -u\n\
         exit 0\n"
    )
}

/// The network under `number` goes from the phone's saved ones.
pub fn forget(number: u32) -> String {
    format!("cmd wifi forget-network {number} </dev/null >/dev/null 2>&1 || exit 3\n")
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
    fn a_script_prints_nothing_of_the_screen_or_the_state_unfiltered() {
        let name = Name::new("ours").unwrap();
        let look = look(&name);
        for line in look.lines().filter(|line| line.contains("<\"$f\"")) {
            assert!(
                line.contains("| sed -n -E ") && line.ends_with("/p'"),
                "{line}"
            );
        }
        assert_eq!(look.matches("<\"$f\"").count(), 7);
        assert!(!look.contains("cat ") && look.contains("trap 'rm -f \"$f\"' EXIT"));
        let state = state(&[name]);
        assert!(!state.contains("MAC") && !state.contains("BSSID"));
        let saved = saved(&Name::new("ours").unwrap());
        assert_eq!(saved.matches("\"$s\"").count(), 1);
        assert!(
            saved.contains("\"$s\" | sed -n -E 's/^([0-9]+) +ours +[^ ]+ *$/\\1/p'"),
            "{saved}"
        );
        let hears = hears(&Name::new("ours").unwrap());
        assert_eq!(hears.matches("\"$s\"").count(), 1);
        assert!(
            hears.contains("\"$s\" | sed -n -E ") && hears.contains(" +ours +\\["),
            "{hears}"
        );
        assert_eq!(state.matches("printf '%s\\n' \"$l\"").count(), 1);
        assert!(state.contains("'WifiInfo: SSID: \"ours\", '*)"), "{state}");
    }

    #[test]
    fn no_command_of_a_script_takes_the_script_s_own_input() {
        let name = Name::new("ours").unwrap();
        let spot = Spot { x: 1, y: 2 };
        for script in [
            state(std::slice::from_ref(&name)),
            SETTINGS.to_owned(),
            look(&name),
            tap(spot),
            draw(spot, spot),
            typed(&Passphrase::new("12345678").unwrap()),
            ENTER.to_owned(),
            BACK.to_owned(),
            saved(&name),
            forget(7),
            hears(&name),
            WIFI_OFF.to_owned(),
            WIFI_ON.to_owned(),
            COUNTRY.to_owned(),
            ping(Ipv4Addr::LOCALHOST, EchoCount::Ten),
        ] {
            let commands = ["cmd ", "am ", "input ", "uiautomator ", "ping "];
            for line in script.lines() {
                if commands.iter().any(|command| line.starts_with(command)) {
                    assert!(line.contains("</dev/null"), "{line}");
                }
            }
        }
    }
}
