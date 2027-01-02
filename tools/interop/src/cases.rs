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
use oer_protocols_ieee80211_testing_radios::network::{
    NETWORK_ON, Network, OWN, PASSWORD, PMK, SSID,
};
use oer_protocols_ieee80211_testing_radios::stand::{
    By, Do, FOREVER, Pace, Plan, PowerSave, STEADY, Shown, retry,
};
use oer_protocols_ieee80211_testing_radios::{both, own};
use serde::{Deserialize, Serialize};

use crate::air::{Air, Does, Forged, Heard, Left, Second, Trouble, is_behind, mhz_of};
use crate::hwsim::Medium;
use crate::names::{Kind, Name, Side};
use crate::numbers::{Kernels, Ours, To, Told};
use crate::space::{Program, Radio, counts_from, written};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ValueEnum)]
pub enum Exchange {
    /// Joining by WPA2, and leaving.
    Wpa2,
    /// The group's key changes, each two seconds.
    GroupKey,
    /// Joining by SAE, its element by hash, management frames protected.
    SaeHashToElement,
    /// The same, its element by hunting and pecking.
    SaeHuntingAndPecking,
    /// Someone without a key says that each of the two leaves, and that the client associates anew. Then the access point ends
    /// the link, under the key.
    Protected,
    /// A new pairwise key: theirs changes it each two seconds, and ours passes over who asks for one.
    PairwiseKey,
    /// A second client comes and leaves, and the group's key changes behind it.
    SecondLeaves,
    /// A second client is heard no more, and the group's key changes each five seconds.
    SecondIsSilent,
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

impl Case {
    /// The last message of a handshake that changes the key is lost. Our station has the new one, and the access point says its
    /// Message 3 again under the old: how a station is to read that is outside of the standard where both keys have one number
    /// (IEEE Std 802.11-2024, 12.6.7, NOTE 3). So the link ends, and has to come back.
    fn loses_the_changed_key(self) -> bool {
        let last = matches!(
            self.trouble,
            Some((
                Name {
                    kind: Kind::Message4,
                    ..
                },
                Trouble::Lost
            ))
        );
        last && self.exchange == Exchange::PairwiseKey
    }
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

/// The address of the second client. The first has the simulator's, whose last octet is 0.
const SECOND: [u8; 6] = [2, 0, 0, 0, 0, 2];
/// How long a key goes in the runs of its change.
const KEY: u32 = 2;
/// The same of the group's beside a client that is silent. `hostapd` waits 3.5 s for one; where its next change begins within
/// that, it gives the clients a new key under the number that it still sends by with the old one.
///
/// SOURCE: hostapd 2.12, `src/ap/wpa_auth.c`, `wpa_group_sm_step` and `wpa_group_setkeys`. Seen 2027-01-02.
const KEY_BESIDE_THE_SILENT: u32 = 5;
/// Each step of a script but a wait lasts so long.
const STEP: u32 = 1_500;

impl Exchange {
    /// How long a link stands, in milliseconds.
    const fn stands(self) -> u32 {
        match self {
            Self::Wpa2 => 6_000,
            Self::GroupKey => 12_000,
            Self::SecondIsSilent => 17_000,
            // A Commit that is lost costs four of them.
            Self::SaeHashToElement | Self::SaeHuntingAndPecking => 10_000,
            Self::Protected | Self::PairwiseKey | Self::SecondLeaves => 9_000,
        }
    }

    /// Each how many seconds the group's key changes, if by time at all.
    const fn renews(self) -> Option<u32> {
        match self {
            Self::GroupKey => Some(KEY),
            Self::SecondIsSilent => Some(KEY_BESIDE_THE_SILENT),
            _ => None,
        }
    }

    const fn network(self) -> Network {
        match self {
            Self::SaeHashToElement | Self::SaeHuntingAndPecking | Self::Protected => Network::Wpa3,
            Self::Wpa2
            | Self::GroupKey
            | Self::PairwiseKey
            | Self::SecondLeaves
            | Self::SecondIsSilent => Network::Wpa2,
        }
    }

    /// The other side's programs' number of the way to the element of SAE.
    const fn element(self) -> u8 {
        match self {
            Self::SaeHuntingAndPecking => 0,
            _ => 1,
        }
    }

    const fn has_a_second(self) -> bool {
        matches!(self, Self::SecondLeaves | Self::SecondIsSilent)
    }

    /// What the tool has happen beside the joining and the leaving: so many milliseconds behind the client's start.
    const fn beside(self, role: Role) -> &'static [(u32, Does)] {
        match (self, role) {
            (Self::Protected, _) => &[
                (2_500, Does::Forges(Forged::TheirsLeaves)),
                (4_000, Does::Forges(Forged::OursLeaves)),
                (5_500, Does::Forges(Forged::AssociatesAgain)),
            ],
            (Self::SecondLeaves, _) => &[
                (1_500, Does::SecondStarts),
                (4_500, Does::SecondCommands("DISCONNECT")),
            ],
            (Self::SecondIsSilent, _) => {
                &[(1_500, Does::SecondStarts), (4_000, Does::SecondIsSilent)]
            }
            (
                Self::Wpa2
                | Self::GroupKey
                | Self::SaeHashToElement
                | Self::SaeHuntingAndPecking
                | Self::PairwiseKey,
                _,
            ) => &[],
        }
    }

    /// Whether the runs of it are to disturb the message `name`. What another exchange disturbs is not disturbed again.
    const fn disturbs(self, name: Name) -> bool {
        let of_the_group = matches!(name.kind, Kind::GroupMessage1 | Kind::GroupMessage2);
        if matches!(name.side, Side::Second) {
            return false;
        }
        match self {
            Self::Wpa2 | Self::SaeHashToElement => true,
            Self::SaeHuntingAndPecking => matches!(name.kind, Kind::Authentication),
            Self::GroupKey => of_the_group && name.nth <= 2,
            Self::SecondLeaves | Self::SecondIsSilent => of_the_group && name.nth == 1,
            Self::Protected => matches!(
                name.kind,
                Kind::SaQueryRequest
                    | Kind::SaQueryResponse
                    | Kind::Disassociation
                    | Kind::Deauthentication
            ),
            Self::PairwiseKey => match name.kind {
                Kind::Message1 | Kind::Message2 | Kind::Message3 | Kind::Message4 => name.nth == 2,
                Kind::KeyRequest => name.nth == 1,
                _ => false,
            },
        }
    }
}

/// More than one message that is lost costs.
static POLICY: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(3).unwrap()));

fn plan<'p>(script: &'p [Do], network: Network, ether: End) -> Plan<'p> {
    Plan {
        by: By::Engine,
        script,
        policy: &POLICY,
        radio: &STEADY,
        cuts: &[],
        pace: Pace::Whole,
        network,
        spacing: Duration::ZERO,
        late: Duration::ZERO,
        ether: Some(ether),
        silence: FOREVER,
        talks: 0,
        power_save: PowerSave::Awake,
    }
}

fn psk() -> String {
    PMK.iter().map(|octet| format!("{octet:02x}")).collect()
}

/// The configuration of their access point, for our station.
fn hostapd(exchange: Exchange) -> String {
    let ssid = String::from_utf8_lossy(SSID);
    let renewal = exchange.renews();
    let renewal = renewal.map_or_else(String::new, |every| format!("wpa_group_rekey={every}\n"));
    let beside = match exchange {
        Exchange::PairwiseKey => format!("wpa_ptk_rekey={KEY}\n"),
        Exchange::SecondLeaves => "wpa_strict_rekey=1\n".to_owned(),
        _ => String::new(),
    };
    let keys = match exchange.network() {
        Network::Wpa3 => format!(
            "wpa_key_mgmt=SAE\nieee80211w=2\nsae_password={}\nsae_pwe={}\n",
            String::from_utf8_lossy(PASSWORD),
            exchange.element()
        ),
        _ => format!("wpa_key_mgmt=WPA-PSK\nwpa_psk={}\n", psk()),
    };
    format!(
        "interface={{interface}}\ndriver=nl80211\nssid={ssid}\nhw_mode=g\nchannel={NETWORK_ON}\nwpa=2\n\
         rsn_pairwise=CCMP\n{keys}{renewal}{beside}"
    )
}

/// That of their station, for our access point.
fn wpa_supplicant(exchange: Exchange) -> String {
    let ssid = String::from_utf8_lossy(SSID);
    // Its client asks for a new one, for who changes it is the access point.
    let asks = match exchange {
        Exchange::PairwiseKey => format!(" wpa_ptk_rekey={KEY}\n"),
        _ => String::new(),
    };
    let keys = match exchange.network() {
        Network::Wpa3 => format!(
            " key_mgmt=SAE\n ieee80211w=2\n sae_password=\"{}\"\n",
            String::from_utf8_lossy(PASSWORD)
        ),
        _ => format!(" key_mgmt=WPA-PSK\n psk={}\n", psk()),
    };
    format!(
        "sae_pwe={}\nnetwork={{\n ssid=\"{ssid}\"\n proto=RSN\n pairwise=CCMP\n scan_freq={}\n{keys}{asks}}}\n",
        exchange.element(),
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
    let second = case.exchange.has_a_second().then(|| {
        let radio = Radio::second(&mut medium, &format!("oer{number}s"), SECOND)?;
        Ok::<_, String>(Second {
            radio,
            program: None,
            silent: false,
        })
    });
    let second = second.transpose()?;
    let kernels = Kernels::new().map_err(|error| format!("a socket: {error}"))?;
    let hostapd_is = laboratorys_hostapd()?;
    let mut starts = |radio: &Radio, side: Side| {
        if (case.role, side) == (Role::Station, Side::Theirs) {
            return Program::new(
                radio,
                (&hostapd_is, &[]),
                directory,
                &hostapd(case.exchange),
            );
        }
        let own = match side {
            Side::Second => directory.join("second"),
            Side::Ours | Side::Theirs => directory.to_owned(),
        };
        std::fs::create_dir_all(&own).map_err(|error| error.to_string())?;
        let program = Path::new("wpa_supplicant");
        let arguments = ["-i{interface}", "-Dnl80211", "-c"];
        Program::new(
            radio,
            (program, &arguments),
            &own,
            &wpa_supplicant(case.exchange),
        )
    };
    let stands = case.exchange.stands();
    let ours = Rc::new(RefCell::new(Told::default()));
    let (shown, heard) = match case.role {
        Role::Station => {
            // Their network has a second to come up in.
            const UP: u32 = 1_000;
            let script: &[Do] = &[
                Do::Waits(UP),
                Do::Connect,
                Do::Waits(stands),
                Do::Disconnect,
            ];
            let mut theirs = vec![(0, Does::Starts)];
            theirs.extend(shifted(case, UP));
            // In one of them the access point ends the link.
            let script = if case.exchange == Exchange::Protected {
                theirs.push((UP.saturating_add(stands), Does::Commands("DISABLE")));
                script.get(..3).unwrap_or(script)
            } else {
                script
            };
            let air = Air::new(
                (medium, radio, second, kernels),
                &mut starts,
                OWN,
                case.trouble,
            );
            let until = UP.saturating_add(stands).saturating_add(2 * STEP);
            meets(air, &theirs, until, async |end| {
                let behind = Ours::<{ both::PEERS }>::new(OWN, Rc::clone(&ours));
                both::lives_with(
                    &plan(script, case.exchange.network(), end),
                    behind,
                    Owner::Lives,
                )
                .await
            })?
        }
        Role::AccessPoint => {
            let leaves = stands.saturating_add(STEP);
            let script = [Do::Start, Do::Waits(leaves), Do::Stop];
            // Our access point ends the link in one of them, and the client in the others.
            const FROM: u32 = 500;
            let mut theirs = vec![(FROM, Does::Starts)];
            theirs.extend(shifted(case, FROM));
            let script: &[Do] = if case.exchange == Exchange::Protected {
                &script
            } else {
                theirs.push((leaves, Does::Commands("DISCONNECT")));
                script.get(..2).unwrap_or(&script)
            };
            let air = Air::new(
                (medium, radio, second, kernels),
                &mut starts,
                both::ACCESS_POINT,
                case.trouble,
            );
            let renewal = GroupRenewal {
                every: case
                    .exchange
                    .renews()
                    .and_then(|every| NonZeroDuration::new(Duration::from_secs(every)))
                    .unwrap_or(both::GROUP_RENEWAL.every),
                ..both::GROUP_RENEWAL
            };
            let until = leaves.saturating_add(STEP);
            meets(air, &theirs, until, async |end| {
                let behind = Ours::<{ own::PEERS }>::new(both::ACCESS_POINT, Rc::clone(&ours));
                own::lives_with(
                    &plan(script, case.exchange.network(), end),
                    behind,
                    (Owner::Lives, renewal),
                )
                .await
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

/// What happens beside in `case`, whose client starts at `from`.
fn shifted(case: Case, from: u32) -> impl Iterator<Item = (u32, Does)> {
    let beside = case.exchange.beside(case.role).iter();
    beside.map(move |(behind, does)| (from.saturating_add(*behind), *does))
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
        None => format!("{number} did not leave the kernel, or under no key of ours"),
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

/// When a new pairwise key took the place of the last, by its handshake: from its Message 3 until behind its last Message 4. What
/// goes within may be lost, for the two sides take the key at two moments and both keys have one number (IEEE Std 802.11-2024,
/// 12.6.19). The first key has no other before it.
fn changing(heard: &Heard) -> Vec<(u64, u64)> {
    /// Until the other side took the key behind a Message 4, and one that came late.
    const BEHIND: u64 = 50;
    let mut all = Vec::new();
    let mut from = None;
    let mut handshakes = 0_u32;
    for went in &heard.went {
        match went.name.kind {
            Kind::Message1 => {
                from = None;
                handshakes = handshakes.saturating_add(1);
            }
            Kind::Message3 if handshakes > 1 && from.is_none() => from = Some(went.at),
            Kind::Message4 => {
                if let Some(from) = from {
                    all.push((from, went.at.saturating_add(BEHIND)));
                }
            }
            _ => {}
        }
    }
    all
}

/// Whether `at` lies within one of `changing`.
fn is_within(changing: &[(u64, u64)], at: Option<u64>) -> bool {
    at.is_some_and(|at| {
        changing
            .iter()
            .any(|(from, until)| (*from..=*until).contains(&at))
    })
}

/// Why that a datagram which `left` the kernel is missing would be the kernel's fault, where it would: two of its processors
/// took the numbers of two frames crosswise.
fn the_kernels(heard: &Heard, left: &Left) -> Option<&'static str> {
    if left.twin {
        return Some("a number that the kernel had given before");
    }
    // Put in order by the sequence numbers, the frame behind has the lower packet number: a replay, which has to go (IEEE Std
    // 802.11-2024, 12.5.2.4.4). A receiver counts them apart for each TID.
    let (key, number) = left.packet?;
    let mut others = heard.left.iter().filter(|other| other.tid == left.tid);
    let crossed = others.any(|other| {
        let (under, ahead) = other.packet.unwrap_or((key, 0));
        under == key && ahead > number && is_behind(other.sequence, left.sequence)
    });
    crossed.then_some("whose packet number the kernel gave against its sequence number")
}

/// The same of the datagram `number` of the series `to`.
fn is_the_kernels(heard: &Heard, to: To, number: u32) -> bool {
    let mut all = heard.left.iter();
    all.any(|left| (left.to, left.number) == (to, number) && the_kernels(heard, left).is_some())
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
    if !heard.unsealed.is_empty() {
        let count = heard.unsealed.len();
        told.push(format!("{count} under the key before, as it changed"));
    }
    if !early.is_empty() {
        told.push(format!("lost before the link stood: {}", early.join(", ")));
    }
    if !unheard.is_empty() {
        let count = unheard.len();
        told.push(format!("{count} to everybody before the link stood"));
    }
    for one in &heard.left {
        if let Some(why) = the_kernels(heard, one) {
            let (to, number) = (one.to, one.number);
            told.push(format!("to {to:?}: {}, {why}", left(heard, to, number)));
        }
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
    if let Some((name, _)) = case.trouble {
        check(heard.troubled, format!("{name} never went"));
    }
    if case.loses_the_changed_key() {
        let holds = matches!(
            words.as_slice(),
            ["Linked", lost, "LinkedAgain", "Disconnected"] if lost.contains("Interrupted")
        );
        check(
            holds,
            format!("our station did not come back by itself: {words:?}"),
        );
        return wrong;
    }
    match case.role {
        Role::Station => {
            // Their access point ends the link in one of them, and our station takes that for no end of its own.
            let holds = match (case.exchange, words.as_slice()) {
                (Exchange::Protected, ["Linked", rest @ ..]) => match rest {
                    [first, ..] => first.contains("Interrupted"),
                    [] => farewell,
                },
                (_, words) => words == ["Linked", "Disconnected"],
            };
            check(holds, format!("our station was told {words:?}"));
            let ours = written(OWN);
            let counts = (
                said(&format!("AP-STA-CONNECTED {ours}")),
                said(&format!("AP-STA-DISCONNECTED {ours}")),
            );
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
                .filter(|word| word.contains("Joined(0)") || word.contains("Left(0)"))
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
    // Only their access point changes a pairwise key.
    let changing = match case.exchange {
        Exchange::PairwiseKey => changing(heard),
        _ => Vec::new(),
    };
    let unsealed: Vec<_> = heard
        .unsealed
        .iter()
        .filter(|(at, _)| !is_within(&changing, Some(*at)))
        .collect();
    check(
        unsealed.is_empty(),
        format!("frames under no key of ours: {unsealed:?}"),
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
                .filter(|number| side == Side::Theirs || !is_the_kernels(heard, to, **number))
                .filter(|number| !is_within(&changing, sent.at(**number)))
                .map(|number| match side {
                    Side::Ours => left(heard, to, *number),
                    Side::Theirs | Side::Second => number.to_string(),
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
    let count = |side: Side, kind: Kind| {
        let went = heard.went.iter();
        went.filter(|went| (went.name.side, went.name.kind) == (side, kind))
            .count()
    };
    let (access_point, client) = match case.role {
        Role::Station => (Side::Theirs, Side::Ours),
        Role::AccessPoint => (Side::Ours, Side::Theirs),
    };
    let least = match case.exchange {
        Exchange::GroupKey => 4,
        Exchange::SecondIsSilent => 2,
        Exchange::SecondLeaves => 1,
        _ => 0,
    };
    let changes = count(access_point, Kind::GroupMessage1);
    check(
        changes >= least,
        format!("the group's key changed {changes} times"),
    );
    match case.exchange {
        Exchange::Protected => {
            for side in [access_point, client] {
                let asked = count(side, Kind::SaQueryRequest);
                let answered = count(side, Kind::SaQueryResponse);
                check(
                    asked >= 1 && answered >= 1,
                    format!("{side:?} asked by SA Query {asked} times and answered {answered}"),
                );
            }
        }
        Exchange::PairwiseKey => {
            let (first, last) = (
                count(access_point, Kind::Message1),
                count(client, Kind::Message4),
            );
            let asked = count(client, Kind::KeyRequest);
            let holds = match case.role {
                Role::Station => first >= 3 && last >= 3,
                // Ours changes it for nobody, and keeps the link of who asks.
                Role::AccessPoint => asked >= 1 && first == 1,
            };
            check(
                holds,
                format!(
                    "{asked} asked for a new pairwise key; {first} first messages, {last} last"
                ),
            );
        }
        Exchange::SecondLeaves | Exchange::SecondIsSilent => {
            let mut said = heard.second_said.iter();
            check(
                said.any(|(_, line)| line.contains("CTRL-EVENT-CONNECTED")),
                "the second client never joined".to_owned(),
            );
        }
        Exchange::Wpa2
        | Exchange::GroupKey
        | Exchange::SaeHashToElement
        | Exchange::SaeHuntingAndPecking => {}
    }
    wrong
}

/// The runs of `case`, disturbed: each message that its undisturbed `outcome` had of an exchange, lost, doubled and late. Of a
/// key that changes again and again the first two changes alone.
pub fn disturbed(case: Case, outcome: &Outcome) -> Vec<Case> {
    let names = outcome.heard.went.iter().map(|went| went.name);
    names
        .filter(|name| case.exchange.disturbs(*name))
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
                said: vec![(2, format!("wlan0: AP-STA-CONNECTED {}", written(OWN)))],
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
                    packet: None,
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
            "9 did not leave the kernel, or under no key of ours"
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
        assert!(!is_the_kernels(&outcome.heard, To::One, 9));
        outcome.heard.left[0].twin = true;
        assert!(
            is_the_kernels(&outcome.heard, To::One, 9)
                && !is_the_kernels(&outcome.heard, To::Everybody, 9)
        );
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

    /// What goes while a pairwise key changes may be lost: from the second handshake's Message 3 on, until behind its last
    /// Message 4. The first key takes nobody's place.
    #[test]
    fn a_key_changes_from_its_third_message_on() {
        let messages = [
            (Kind::Message1, 10),
            (Kind::Message3, 12),
            (Kind::Message4, 13),
            (Kind::Message1, 2_000),
            (Kind::Message3, 2_010),
            (Kind::Message4, 2_011),
            (Kind::Message3, 3_010),
            (Kind::Message4, 3_011),
        ];
        let heard = Heard {
            went: messages
                .map(|(kind, at)| Went {
                    name: name(kind),
                    at,
                })
                .to_vec(),
            ..Heard::default()
        };
        let changing = changing(&heard);
        assert!(
            [2_010, 2_500, 3_040]
                .iter()
                .all(|at| is_within(&changing, Some(*at)))
        );
        assert!(
            ![12, 2_009, 3_100]
                .iter()
                .any(|at| is_within(&changing, Some(*at)))
        );
        assert!(!is_within(&changing, None));
    }

    /// Two processors of the kernel's took the numbers of two frames crosswise: the one that is a replay once they are in order
    /// is the kernel's to lose, and no other. Under another key, or in another TID, the packet numbers are not compared.
    #[test]
    fn packet_numbers_against_the_order_are_the_kernels() {
        let row = |sequence, packet| Left {
            at: 700,
            tid: Some(0),
            sequence,
            overtaken: false,
            twin: false,
            packet: Some((0, packet)),
            to: To::One,
            number: u32::from(sequence),
        };
        let mut heard = Heard {
            left: vec![row(1, 2), row(3, 3), row(2, 4)],
            ..Heard::default()
        };
        let the_kernels =
            |heard: &Heard| [1, 2, 3].map(|number| is_the_kernels(heard, To::One, number));
        assert_eq!(the_kernels(&heard), [false, false, true]);
        heard.left[2].packet = Some((1, 4));
        assert_eq!(the_kernels(&heard), [false; 3]);
        heard.left[2] = Left {
            tid: Some(6),
            ..row(2, 4)
        };
        assert_eq!(the_kernels(&heard), [false; 3]);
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
        // What another exchange has is not disturbed again, and the second client's is not at all.
        let by_sae = Case {
            exchange: Exchange::SaeHuntingAndPecking,
            ..case(None)
        };
        assert_eq!(disturbed(by_sae, &outcome).len(), 3);
        let mut second = outcome;
        for went in &mut second.heard.went {
            went.name.side = Side::Second;
        }
        assert!(disturbed(case(None), &second).is_empty());
    }
}
