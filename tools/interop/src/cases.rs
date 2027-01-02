//! The exchanges, each of our two roles against the program of the other side's, and what a run of one has to show.

use std::cell::RefCell;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use clap::ValueEnum;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy};
use oer_protocols_ieee80211_core_roles_ap::policy::GroupRenewal;
use oer_protocols_ieee80211_testing_radios::curve::Owner;
use oer_protocols_ieee80211_testing_radios::ether::{self, End};
use oer_protocols_ieee80211_testing_radios::network::{NETWORK_ON, Network, OWN, PMK, SSID};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Pace, Plan, STEADY, Shown, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};
use serde::{Deserialize, Serialize};

use crate::air::{Air, Does, Heard, Left, Trouble, mhz_of};
use crate::hwsim::Medium;
use crate::names::{Kind, Name, Side};
use crate::numbers::{Kernels, Ours, To, Told};
use crate::space::{Program, Radio, counts_from};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ValueEnum)]
pub enum Exchange {
    /// Joining by WPA2, and leaving.
    Wpa2,
    /// The group's key changes, each two seconds.
    GroupKey,
}

/// Which of the two roles is ours.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ValueEnum)]
pub enum Role {
    Station,
    AccessPoint,
}

/// One run of one exchange.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Case {
    pub exchange: Exchange,
    pub role: Role,
    pub trouble: Option<(Name, Trouble)>,
}

impl core::fmt::Display for Case {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Self {
            exchange,
            role,
            trouble,
        } = self;
        write!(f, "{exchange:?}, our {role:?}")?;
        match trouble {
            Some((name, trouble)) => write!(f, ", {name} {trouble:?}"),
            None => f.write_str(", undisturbed"),
        }
    }
}

/// What a run showed of both sides.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Outcome {
    /// What our application was told, and after how many milliseconds.
    pub told: Vec<(u64, String)>,
    /// What our side sent, and what came to it.
    pub ours: Told,
    pub heard: Heard,
}

/// How long the group's key goes in the runs of its change.
const KEY: Duration = Duration::from_secs(2);
/// Each step of a script but a wait lasts so long.
const STEP: u32 = 1_500;

impl Exchange {
    /// How long a link stands, in milliseconds.
    const fn stands(self) -> u32 {
        match self {
            Self::Wpa2 => 6_000,
            Self::GroupKey => 12_000,
        }
    }

    const fn changes_the_key(self) -> bool {
        matches!(self, Self::GroupKey)
    }
}

/// More than one message that is lost costs.
static POLICY: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(3).unwrap()));

fn plan<'p>(script: &'p [Do], ether: End) -> Plan<'p> {
    Plan {
        by: By::Engine,
        script,
        policy: &POLICY,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network: Network::Wpa2,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: Some(ether),
        silence: FOREVER,
        talks: 0,
    }
}

fn psk() -> String {
    PMK.iter().map(|octet| format!("{octet:02x}")).collect()
}

/// The configuration of their access point, for our station.
fn hostapd(exchange: Exchange) -> String {
    let ssid = String::from_utf8_lossy(SSID);
    let renewal = if exchange.changes_the_key() {
        format!("wpa_group_rekey={}\n", KEY.as_micros() / 1_000_000)
    } else {
        String::new()
    };
    format!(
        "interface={{interface}}\ndriver=nl80211\nssid={ssid}\nhw_mode=g\nchannel={NETWORK_ON}\nwpa=2\nwpa_psk={}\n\
         wpa_key_mgmt=WPA-PSK\nrsn_pairwise=CCMP\n{renewal}",
        psk()
    )
}

/// That of their station, for our access point.
fn wpa_supplicant() -> String {
    let ssid = String::from_utf8_lossy(SSID);
    format!(
        "network={{\n ssid=\"{ssid}\"\n psk={}\n key_mgmt=WPA-PSK\n proto=RSN\n pairwise=CCMP\n scan_freq={}\n}}\n",
        psk(),
        mhz_of(NETWORK_ON)
    )
}

/// The laboratory's `hostapd`.
pub fn laboratorys_hostapd() -> Result<PathBuf, String> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")));
    let hostapd = data
        .ok_or("neither XDG_DATA_HOME nor HOME is set")?
        .join("open-esp-radio/hostapd/hostapd");
    if hostapd.is_file() {
        return Ok(hostapd);
    }
    Err(format!(
        "{} is not there; the laboratory makes it: cargo stand fixture build-hostapd",
        hostapd.display()
    ))
}

/// Run `case` in this space, which is the one of this `number` on the computer; `directory` is the run's own.
pub fn runs(case: Case, number: u32, directory: &Path) -> Result<Outcome, String> {
    counts_from(number)?;
    let mut medium = Medium::registers(number)?;
    let radio = Radio::new(&mut medium, &format!("oer{number}"))?;
    let kernels = Kernels::new().map_err(|error| format!("a socket: {error}"))?;
    let program = match case.role {
        Role::Station => laboratorys_hostapd()?,
        Role::AccessPoint => PathBuf::from("wpa_supplicant"),
    };
    let mut starts = |radio: &Radio| match case.role {
        Role::Station => Program::new(radio, (&program, &[]), directory, &hostapd(case.exchange)),
        Role::AccessPoint => Program::new(
            radio,
            (&program, &["-i{interface}", "-Dnl80211", "-c"]),
            directory,
            &wpa_supplicant(),
        ),
    };
    let stands = case.exchange.stands();
    let ours = Rc::new(RefCell::new(Told::default()));
    let (shown, heard) = match case.role {
        Role::Station => {
            // Their network has a second to come up in.
            const UP: u32 = 1_000;
            let script = [
                Do::Waits(UP),
                Do::Connect,
                Do::Waits(stands),
                Do::Disconnect,
            ];
            let air = Air::new((medium, radio, kernels), &mut starts, OWN, case.trouble);
            let until = UP.saturating_add(stands).saturating_add(2 * STEP);
            meets(air, &[(0, Does::Starts)], until, async |end| {
                let behind = Ours::<{ both::PEERS }>::new(OWN, Rc::clone(&ours));
                both::lives_with(&plan(&script, end), behind, Owner::Lives).await
            })?
        }
        Role::AccessPoint => {
            let leaves = stands.saturating_add(STEP);
            let script = [Do::Start, Do::Waits(leaves)];
            let air = Air::new(
                (medium, radio, kernels),
                &mut starts,
                both::ACCESS_POINT,
                case.trouble,
            );
            let renewal = GroupRenewal {
                every: if case.exchange.changes_the_key() {
                    NonZeroDuration::new(KEY).ok_or("a key lasts")?
                } else {
                    both::GROUP_RENEWAL.every
                },
                ..both::GROUP_RENEWAL
            };
            let theirs = [(500, Does::Starts), (leaves, Does::Commands("DISCONNECT"))];
            let until = leaves.saturating_add(STEP);
            meets(air, &theirs, until, async |end| {
                let behind = Ours::<{ own::PEERS }>::new(both::ACCESS_POINT, Rc::clone(&ours));
                own::lives_with(&plan(&script, end), behind, (Owner::Lives, renewal)).await
            })?
        }
    };
    let told = shown.told.iter().zip(&shown.at);
    Ok(Outcome {
        told: told
            .map(|(told, at)| (at.as_micros() / 1_000, format!("{told:?}")))
            .collect(),
        ours: ours.borrow().clone(),
        heard,
    })
}

/// Have our radio, which `lives`, and the kernel's over one `air`.
fn meets(
    mut air: Air<'_>,
    script: &[(u32, Does)],
    until: u32,
    lives: impl AsyncFnOnce(End) -> Shown,
) -> Result<(Shown, Heard), String> {
    let (shown, carried, _) = ether::meet(None, lives, async |end| {
        air.carries(&end, script, Duration::from_millis(until))
            .await
    });
    carried?;
    Ok((shown, air.heard))
}

/// In which millisecond the link stood by the word of both: our application was told, and the other side's program had one.
/// `None` where one of them did not. What was sent until then is no fault of anybody's that is lost: the kernel gives all that
/// it kept as its own port opens, which is before the other side's.
fn stood(case: Case, outcome: &Outcome) -> Option<u64> {
    let ours = match case.role {
        Role::Station => "Linked",
        Role::AccessPoint => "Joined",
    };
    let told = outcome.told.iter().find(|(_, told)| told.contains(ours))?;
    Some(told.0.max(outcome.heard.linked?))
}

/// How the datagram `number` of the series `to` left the kernel's radio.
fn left(heard: &Heard, to: To, number: u32) -> String {
    let mut all = heard.left.iter();
    match all.find(|left| (left.to, left.number) == (to, number)) {
        None => format!("{number} never left the kernel"),
        Some(left) => {
            let tid = left
                .tid
                .map_or_else(|| "no TID".to_owned(), |tid| format!("TID {tid}"));
            let order = if left.overtaken {
                ", which the kernel had overtaken"
            } else {
                ""
            };
            format!(
                "{number} left at {} as {} of {tid}{order}",
                left.at, left.sequence
            )
        }
    }
}

/// Whether the datagram `number` of the series `to` left the kernel under another one's number: that it is missing is the
/// kernel's fault.
fn is_twin(heard: &Heard, to: To, number: u32) -> bool {
    let mut all = heard.left.iter();
    all.any(|left| left.twin && (left.to, left.number) == (to, number))
}

/// What a right run has to tell all the same: what left the kernel before the link stood and did not come, and how often the
/// kernel overtook itself. Our side sends nothing before it has a link.
pub fn beside(case: Case, outcome: &Outcome) -> Option<String> {
    let heard = &outcome.heard;
    let from = heard.sent.first_behind(stood(case, outcome)?);
    let came = &outcome.ours.came;
    let early = heard.left.iter().filter(|left| {
        let series = match left.to {
            To::One => &came.to_one,
            To::Everybody => &came.to_everybody,
        };
        left.number < from && !series.has(left.number)
    });
    // To everybody it speaks before anybody is there, too.
    let (early, unheard): (Vec<&Left>, Vec<&Left>) = early.partition(|one| one.to == To::One);
    let early: Vec<String> = early
        .iter()
        .map(|one| left(heard, one.to, one.number))
        .collect();
    let overtaken = heard.left.iter().filter(|left| left.overtaken).count();
    let mut told = Vec::new();
    if !early.is_empty() {
        told.push(format!("lost before the link stood: {}", early.join(", ")));
    }
    if !unheard.is_empty() {
        let count = unheard.len();
        told.push(format!("{count} to everybody before the link stood"));
    }
    for twin in heard.left.iter().filter(|left| left.twin) {
        let (to, number) = (twin.to, twin.number);
        told.push(format!(
            "to {to:?}: {}, a number that the kernel had given before",
            left(heard, to, number)
        ));
    }
    if overtaken > 0 {
        told.push(format!("the kernel overtook itself {overtaken} times"));
    }
    (!told.is_empty()).then(|| told.join("; "))
}

/// What a run of `case` should have shown and did not.
pub fn judges(case: Case, outcome: &Outcome) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut check = |holds: bool, what: String| {
        if !holds {
            wrong.push(what);
        }
    };
    let Outcome { told, ours, heard } = outcome;
    let words: Vec<&str> = told.iter().map(|(_, told)| told.as_str()).collect();
    let said = |word: &str| {
        heard
            .said
            .iter()
            .filter(|(_, line)| line.contains(word))
            .count()
    };
    // The farewell that is lost leaves the one that did not hear it waiting.
    let is_lost = |kind: Kind| {
        case.trouble
            .is_some_and(|(name, trouble)| name.kind == kind && trouble == Trouble::Lost)
    };
    let farewell = is_lost(Kind::Disassociation) || is_lost(Kind::Deauthentication);
    match case.role {
        Role::Station => {
            check(
                words == ["Linked", "Disconnected"],
                format!("our station was told {words:?}"),
            );
            let counts = (said("AP-STA-CONNECTED"), said("AP-STA-DISCONNECTED"));
            check(
                counts.0 == 1 && (counts.1 == 1 || farewell),
                format!("their access point saw it join and leave {counts:?} times"),
            );
        }
        Role::AccessPoint => {
            let expected: &[_] = if farewell {
                &["Joined", ""]
            } else {
                &["Joined", "Left"]
            };
            let clients: Vec<&str> = words
                .iter()
                .filter(|word| word.contains("Joined") || word.contains("Left"))
                .copied()
                .collect();
            let fits = expected
                .iter()
                .enumerate()
                .all(|(at, word)| clients.get(at).is_none_or(|told| told.contains(word)));
            check(
                fits && (clients.len() == 2 || (farewell && clients.len() == 1)),
                format!("our access point was told {words:?}"),
            );
            let joined = said("CTRL-EVENT-CONNECTED");
            check(joined == 1, format!("their station joined {joined} times"));
        }
    }
    if let Some((name, _)) = case.trouble {
        check(heard.troubled, format!("{name} never went"));
    }
    check(
        heard.unsealed.is_empty(),
        format!("frames under no key of ours: {:?}", heard.unsealed),
    );
    check(
        heard.refused.is_empty(),
        format!("refused: {:?}", heard.refused),
    );
    let stood = stood(case, outcome);
    check(
        stood.is_some(),
        "the two sides never agreed on a link".to_owned(),
    );
    for (way, sent, side) in [
        (&ours.came, &heard.sent, Side::Ours),
        (&heard.came, &ours.sent, Side::Theirs),
    ] {
        let Some(from) = stood.map(|at| sent.first_behind(at)) else {
            continue;
        };
        // One of the two that stops before the other lost its key.
        let ends = (way.to_one.last(), way.to_everybody.last());
        let together = match ends {
            (Some(one), Some(everybody)) => one.abs_diff(everybody) <= 2,
            (None, _) | (_, None) => false,
        };
        check(
            together,
            format!("to {side:?}: the last to one and to everybody are {ends:?}"),
        );
        for (series, to) in [(&way.to_one, To::One), (&way.to_everybody, To::Everybody)] {
            let missing = series.missing(from);
            let told: Vec<String> = missing
                .iter()
                .filter(|number| side == Side::Theirs || !is_twin(heard, to, **number))
                .map(|number| match side {
                    Side::Ours => left(heard, to, *number),
                    Side::Theirs => number.to_string(),
                })
                .collect();
            // A second and a half of them at the least.
            check(
                series.count(from) >= 30 && told.is_empty(),
                format!(
                    "to {side:?}, to {to:?}: {} datagrams came since the link stood, and these did not: {told:?}",
                    series.count(from)
                ),
            );
            // The numbers of the cipher and the filter of duplicates are there against it.
            check(
                series.again.is_empty(),
                format!("to {side:?}, to {to:?}: came again: {:?}", series.again),
            );
        }
    }
    if case.exchange.changes_the_key() {
        let teller = match case.role {
            Role::Station => Side::Theirs,
            Role::AccessPoint => Side::Ours,
        };
        let changes = heard
            .went
            .iter()
            .filter(|went| (went.name.side, went.name.kind) == (teller, Kind::GroupMessage1))
            .count();
        check(
            changes >= 4,
            format!("the group's key changed {changes} times"),
        );
    }
    wrong
}

/// The runs of `case`, disturbed: each message that its undisturbed `outcome` had of an exchange, lost, doubled and late. Of a
/// key that changes again and again the first two changes alone.
pub fn disturbed(case: Case, outcome: &Outcome) -> Vec<Case> {
    let names = outcome.heard.went.iter().map(|went| went.name);
    let of_the_key = |kind| matches!(kind, Kind::GroupMessage1 | Kind::GroupMessage2);
    names
        .filter(|name| {
            if case.exchange.changes_the_key() {
                of_the_key(name.kind) && name.nth <= 2
            } else {
                true
            }
        })
        .flat_map(|name| {
            Trouble::ALL.map(|trouble| Case {
                trouble: Some((name, trouble)),
                ..case
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::air::Went;

    fn case(trouble: Option<(Name, Trouble)>) -> Case {
        Case {
            exchange: Exchange::Wpa2,
            role: Role::Station,
            trouble,
        }
    }

    fn name(kind: Kind) -> Name {
        Name {
            side: Side::Ours,
            kind,
            nth: 1,
        }
    }

    /// A run in which both sides agree is right; one in which a side did not see the other leave is not, unless the air lost
    /// that word.
    #[test]
    fn what_the_air_lost_is_nobodys_fault() {
        let mut outcome = Outcome {
            told: vec![(1, "Linked".to_owned()), (9, "Disconnected".to_owned())],
            ours: Told::default(),
            heard: Heard {
                said: vec![(2, "wlan0: AP-STA-CONNECTED".to_owned())],
                troubled: true,
                ..Heard::default()
            },
        };
        let left = |wrong: &[String]| wrong.iter().any(|one| one.contains("join and leave"));
        assert!(left(&judges(case(None), &outcome)));
        let lost = case(Some((name(Kind::Deauthentication), Trouble::Lost)));
        assert!(!left(&judges(lost, &outcome)));
        outcome.heard.troubled = false;
        let wrong = judges(lost, &outcome);
        assert!(
            wrong.iter().any(|one| one.contains("never went")),
            "{wrong:?}"
        );
    }

    /// What goes before both sides say that the link stands is told and not judged; what goes behind is judged, and told with how
    /// it left the kernel.
    #[test]
    fn a_link_stands_by_the_word_of_both() {
        let mut outcome = Outcome {
            told: vec![(400, "Linked".to_owned())],
            ours: Told::default(),
            heard: Heard {
                linked: Some(300),
                left: vec![Left {
                    at: 451,
                    tid: Some(0),
                    sequence: 7,
                    overtaken: true,
                    twin: false,
                    to: To::One,
                    number: 9,
                }],
                ..Heard::default()
            },
        };
        assert_eq!(stood(case(None), &outcome), Some(400));
        assert_eq!(
            left(&outcome.heard, To::One, 9),
            "9 left at 451 as 7 of TID 0, which the kernel had overtaken"
        );
        assert_eq!(
            left(&outcome.heard, To::Everybody, 9),
            "9 never left the kernel"
        );
        let told = beside(case(None), &outcome);
        assert_eq!(told.as_deref(), Some("the kernel overtook itself 1 times"));
        // The same, sent before both had the link.
        outcome.heard.sent = (0..10).map(|number| number * 40).collect();
        let told = beside(case(None), &outcome).unwrap();
        assert!(
            told.starts_with("lost before the link stood: 9 left"),
            "{told}"
        );
        // Under a number that another had, it is the kernel's fault and told as that.
        assert!(!is_twin(&outcome.heard, To::One, 9));
        outcome.heard.left[0].twin = true;
        assert!(is_twin(&outcome.heard, To::One, 9) && !is_twin(&outcome.heard, To::Everybody, 9));
        let told = beside(case(None), &outcome).unwrap();
        assert!(told.contains("had given before"), "{told}");
        outcome.heard.linked = None;
        assert_eq!(stood(case(None), &outcome), None);
        let wrong = judges(case(None), &outcome);
        assert!(
            wrong.iter().any(|one| one.contains("never agreed")),
            "{wrong:?}"
        );
    }

    /// Every message of a run is disturbed in each way.
    #[test]
    fn each_message_is_disturbed_in_each_way() {
        let outcome = Outcome {
            told: Vec::new(),
            ours: Told::default(),
            heard: Heard {
                went: [Kind::Authentication, Kind::GroupMessage1]
                    .map(|kind| Went {
                        name: name(kind),
                        at: 0,
                    })
                    .to_vec(),
                ..Heard::default()
            },
        };
        assert_eq!(disturbed(case(None), &outcome).len(), 6);
        let of_the_key = Case {
            exchange: Exchange::GroupKey,
            ..case(None)
        };
        assert_eq!(disturbed(of_the_key, &outcome).len(), 3);
    }
}
