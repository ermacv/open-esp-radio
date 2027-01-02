//! The machine through its public inputs and actions. A [`Bench`] writes
//! each step down as words; a [`Client`] is the other side, with its own
//! frames and its own keys.

use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use std::boxed::Box;
use std::string::{String, ToString};
use std::vec::Vec;
use std::{format, vec};

use crate::security_policy::RsnOverriding;
use oer_portable_crypto_contracts_engine::random::RandomRefused;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_contracts_lower_mac::BssChannel;
use oer_protocols_ieee80211_contracts_lower_mac::{BeforePayload, EdcaParameterSet, FrameRoom};
use oer_protocols_ieee80211_core_datapath::engine::Watched;
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BssKeys, BssTickets, ClientEndWord, ClientReading, ClientWord, Done,
    EmptyBssKeyRoom, EmptyRooms, FrameTicket, LastHeard, NotStarted, Starts, TicketOf, bss_kind,
};
use oer_protocols_ieee80211_core_security_rsn::EapolKeyMessage;
use oer_protocols_ieee80211_core_security_rsn::{
    EapolKeyFrame, Pmk, Ptk, PtkContext,
    frames::OwnedAssociationSecurityIes,
    sa_query::SaQueryNumbers,
    sae::{
        SaeKeys, SaePassword,
        anti_clogging::SaeTokenPeriod,
        computation::{Progress, SaeCredential},
        responder::SaePolicy,
        station::{SaeCommitted, SaeCommitting},
        token::{SaeTokenDerivation, SaeTokenProgress},
    },
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, AgreementAsk};
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId};
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::eapol::Nonce;
use oer_protocols_ieee80211_wire::qos::Priorities;
use oer_protocols_ieee80211_wire::sae::SaeOfferedCommit;
use oer_protocols_ieee80211_wire::security::overriding::{RsnVariant, SNONCE_COOKIE};
use oer_protocols_ieee80211_wire::security::rsn::Akm;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use oer_protocols_radio_regulatory::TEST_DOMAIN;

use super::run::Run;
use super::*;
use crate::client::Exchanging;
use crate::policy::{ApPolicyValues, GroupRenewal};
use crate::profile::ApClientLimit;
use crate::profile::ApSecurity;
use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
use oer_protocols_ieee80211_wire::management_protection::SaQuery;
use oer_protocols_ieee80211_wire::{
    ap::profile::LegacyRates,
    extensions::wmm::{WmmAcParameters, WmmParameterSet},
    ht::HtLocalCapabilities,
};

mod agreements;
mod both;
mod golden;
mod life;
mod renewal;
mod table;
mod wpa3;

/// An advertisement of one-stream HT with the ordinary legacy rates.
const ADVERTISEMENT: Advertisement = match Advertisement::new(
    LegacyRates::DSSS_BASIC,
    HtLocalCapabilities::new(
        oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0x03]),
    ),
    WmmParameterSet::new(
        oer_portable_values_bounded::bits::U8::constant::<4>(),
        oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
        [WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: oer_portable_values_bounded::bits::U8::constant::<3>(),
            ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
            ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
            txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(0),
        }; 4],
    ),
    oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([0x21, 0x04]),
) {
    Some(value) => value,
    None => panic!("the advertisement leaves Privacy to the security mode"),
};

const AP: [u8; 6] = [0x02, 0, 0, 0, 0, 0xa0];
const SSID: &[u8] = b"test-ap";
const PMK: [u8; 32] = [0x33; 32];
/// The supplicant's RSN element: PSK, CCMP, CCMP.
const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
const CLIENTS: usize = 3;
const EXCHANGES: usize = 4;
/// The same of a WPA3 client: SAE, able to protect its management frames.
const RSN3: [u8; 28] = [
    0x30, 26, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 8, 0x80, 0, 0,
    0, 0, 0x0f, 0xac, 6,
];
/// Its RSNXE: hash to element.
const RSNXE3: [u8; 3] = [244, 1, 0x20];
const PASSWORD: &[u8] = b"mekmitasdigoat";

type Ap<'r> = AccessPoint<'r, 'static, Types, ModelCaps, CLIENTS, EXCHANGES>;
type ApRoom<'r> = AccessPointRoom<'r, 'static, Types, ModelCaps, CLIENTS, EXCHANGES>;

/// What the access point under test shares with its engine, which is the bench.
enum Types {}
/// The signal of every frame over the noise floor.
const METRIC: LinkMetric = LinkMetric::new(
    oer_portable_values_power::Dbm::new(-40),
    oer_portable_values_power::Dbm::new(-95),
);

impl AccessPointTypes for Types {
    type Tickets = ();
    type Block = Block;
    type Curve = MayAsk;
}

/// The right to ask the curve engine.
struct MayAsk;

/// What an engine answers, with the right again.
type Computed = (Completion<ResponderAsker>, MayAsk);

/// A block of a port.
struct Block(Vec<u8>);

impl FrameRoom for Block {
    fn front(&self) -> BeforePayload {
        BeforePayload::ZERO
    }
    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// Of a frame whose time was over.
const NOT_SENT: FrameEnd = FrameEnd::NotSent(Unsent::Over);

/// A place of what crosses to the engine.
fn leaked<V>() -> &'static mut MaybeUninit<V> {
    Box::leak(Box::new(MaybeUninit::uninit()))
}

type Permits = Occupied<'static, AccessPointPermits<Types, ModelCaps, CLIENTS>>;

/// The permits of an access point whose blocks have `octets` octets.
fn permits(octets: usize) -> Permits {
    let of_the_bss = BssPermits {
        tickets: BssTickets::of([(); BSS_COMMANDS]),
        blocks: core::array::from_fn(|_| Block(vec![0xa5; octets])),
        bss: leaked(),
        key: leaked(),
        curve: MayAsk,
    };
    let tickets = ClientTickets {
        words: [(); CLIENTS],
        queries: [(); CLIENTS],
        watches: [(); CLIENTS],
    };
    let rooms = ClientRooms {
        links: core::array::from_fn(|_| leaked()),
        keys: core::array::from_fn(|_| leaked()),
    };
    AccessPointPermits::place(leaked(), of_the_bss, tickets, rooms)
}

const POLICY: ApPolicyValues = ApPolicyValues {
    association: NonZeroDuration::constant::<15_000_000>(),
    handshake_first: NonZeroDuration::constant::<100_000>(),
    handshake_later: NonZeroDuration::constant::<1_000_000>(),
    handshake_repeats: Index::constant::<3>(),
    inactivity: NonZeroDuration::constant::<300_000_000>(),
    // Twenty beacons of 100 time units.
    sleep: NonZeroDuration::constant::<{ 20 * 100 * 1024 }>(),
    frame: NonZeroDuration::constant::<500_000>(),
    answer: NonZeroDuration::constant::<4_000>(),
    group_window: oer_protocols_ieee80211_core_datapath::engine::GroupWindow::new(
        core::num::NonZeroU8::new(4).unwrap(),
    ),
    sae: SaePolicy {
        open: 2,
        kept: NonZeroDuration::constant::<15_000_000>(),
        token_period: SaeTokenPeriod::new(NonZeroDuration::constant::<60_000_000>()),
    },
    sa_query: SaQueryNumbers {
        retry: NonZeroDuration::constant::<200_000>(),
        timeout: NonZeroDuration::constant::<1_024_000>(),
    },
    stranger: NonZeroDuration::constant::<1_000_000>(),
    agreements: ClientAgreements::Nothing,
    group_renewal: GroupRenewal {
        behind_a_leave: NonZeroDuration::constant::<500_000>(),
        every: NonZeroDuration::constant::<86_400_000_000>(),
    },
};

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

/// A random source of distinct draws, or a spent one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Random {
    Next(u8),
    Spent,
}

impl RandomSource for Random {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        let Self::Next(next) = self else {
            return Err(RandomRefused);
        };
        // An ANonce of zeros is none.
        *next = next.checked_add(1).unwrap_or(1);
        octets.fill(*next);
        Ok(())
    }
}

/// The access point, its engine, which is the bench, and what it did, in words.
struct Bench<'p> {
    ap: Occupied<'p, Ap<'p>>,
    /// The network of the next start.
    network: ApProfile<CLIENTS>,
    random: Random,
    now: u64,
    /// The last packet number of the group key.
    group_number: u64,
    /// When a client was last heard.
    heard: u64,
    /// And by a frame that its key verified.
    verified: u64,
    did: Vec<String>,
    /// The last frame handed out, and how it is to go.
    frame: Vec<u8>,
    order: Option<FrameOrder>,
    /// Every frame handed out.
    sent: Vec<Vec<u8>>,
    /// The frames that are on their way: whose, and what comes back with the end.
    out: Vec<Out>,
    /// When a client's word ends.
    lane: Lane,
    /// The clients that a question is on its way to.
    asked: Vec<DataClient<CLIENTS>>,
    /// The clients whose TIDs are watched, and which.
    watched: Vec<(DataClient<CLIENTS>, Priorities)>,
    /// The last request for an agreement.
    ask: Option<AgreementAsk>,
    /// Until when the last question goes.
    until: Option<Instant>,
    /// The start that is on its way.
    starting: Option<(BssFacts<ModelCaps>, BssKeys)>,
    curve: CurveEngine,
    /// What the last association made known.
    made: Option<ClientFacts>,
    /// How the link is protected of the client that joined last.
    joined: Option<LinkSecurity>,
    /// The link that was made last.
    link: Option<ClientLink>,
    /// What the members ask of every transmitter, as the engine was told last.
    protection: Option<ApBssProtection>,
    /// The switch that it was told last.
    switch: Option<BssSwitch>,
    /// The group's next key, which the engine was told.
    changes: Option<(TicketOf<bss_kind::GroupKey, ()>, EmptyBssKeyRoom)>,
}

/// A frame that is on its way.
struct Out {
    tag: TxTag<CLIENTS>,
    ticket: FrameTicket<()>,
    block: Block,
    rooms: EmptyRooms,
}

/// The clients' lane of the engine.
enum Lane {
    /// Each word ends at once.
    Runs,
    /// Each ends when the test says so.
    Holds(Vec<ClientEnd<(), CLIENTS>>),
}

/// The curve engine beside the machine.
enum CurveEngine {
    /// Each operation ends at once.
    Runs,
    /// Each ends when the test hands its completion in, with the right that it was asked with.
    Holds(Vec<Computed>),
}

/// What the network says of its country, whose channels are 1 and 6.
static COUNTRY: BssCountry = {
    let [one, six] = [channel_of(1), channel_of(6)];
    match BssChannel::<ModelCaps>::all(&TEST_DOMAIN, &ADVERTISEMENT, [one, six]) {
        Ok(channels) => BssChannel::country(&channels),
        Err(_) => panic!("the domain permits them"),
    }
};

const fn channel_of(number: u8) -> Channel {
    match Channel::ghz2_4(number, ChannelWidth::Mhz20) {
        Ok(channel) => channel,
        Err(_) => panic!("a channel"),
    }
}

const fn config() -> ApConfig<ModelCaps> {
    ApConfig {
        address: match IndividualAddress::new(Eui48::new(AP)) {
            Some(address) => address,
            None => panic!("an individual address"),
        },
        advertisement: &ADVERTISEMENT,
        country: &COUNTRY,
        edca: match SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT) {
            Some(edca) => edca,
            None => panic!("the port contends by the standard's set"),
        },
        policy: match ApPolicy::new(POLICY) {
            Ok(policy) => policy,
            Err(_) => panic!("a policy"),
        },
    }
}

/// The 2.4 GHz channel `number`.
fn channel(number: u8) -> BssChannel<ModelCaps> {
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    let [channel] = BssChannel::all(&TEST_DOMAIN, &ADVERTISEMENT, [channel]).unwrap();
    channel
}

/// The beacons' interval.
const INTERVAL: BeaconInterval = BeaconInterval::new(TimeUnits::new(100)).unwrap();

fn profile(security: ApSecurity, limit: usize) -> ApProfile<CLIENTS> {
    ApProfile {
        ssid: Ssid::new(SSID).unwrap(),
        security,
        dtim_period: DtimPeriod::new(2).unwrap(),
        limit: ApClientLimit::new(limit).unwrap(),
    }
}

/// The password and the token of the network's name.
fn credential() -> SaeCredential {
    let password = SaePassword::new(PASSWORD).unwrap();
    let mut derivation = SaeTokenDerivation::new(SSID, &password, None, &mut software()).unwrap();
    loop {
        let operation = derivation.operation().unwrap();
        let completion = oer_portable_crypto_software_curve::run(operation);
        if let SaeTokenProgress::Derived(token) = derivation.completed(completion).unwrap() {
            return SaeCredential { password, token };
        }
    }
}

/// A WPA3 network.
fn wpa3() -> ApSecurity {
    ApSecurity::Wpa3 {
        credential: credential(),
        transition: PersonalTransition::Unsaid,
    }
}

/// A network of both, of one password.
fn both() -> ApSecurity {
    ApSecurity::Wpa2AndWpa3 {
        pmk: Pmk::from_bytes(PMK),
        credential: credential(),
        transition: PersonalTransition::Unsaid,
        overriding: RsnOverriding::Without,
    }
}

/// The same, SAE in an element beside the RSN element.
fn overridden() -> ApSecurity {
    ApSecurity::Wpa2AndWpa3 {
        pmk: Pmk::from_bytes(PMK),
        credential: credential(),
        transition: PersonalTransition::Unsaid,
        overriding: RsnOverriding::With,
    }
}

const fn wpa2() -> ApSecurity {
    ApSecurity::Wpa2 {
        pmk: Pmk::from_bytes(PMK),
    }
}

impl<'p> Bench<'p> {
    /// An idle access point without a network.
    fn idle(place: &'p mut MaybeUninit<ApRoom<'p>>) -> Self {
        Self::with(place, permits(AP_FRAME_CAPACITY))
    }

    /// The same with `permits`.
    fn with(place: &'p mut MaybeUninit<ApRoom<'p>>, permits: Permits) -> Self {
        Self::by(place, config(), permits)
    }

    /// The same of `config`.
    fn by(
        place: &'p mut MaybeUninit<ApRoom<'p>>,
        config: ApConfig<ModelCaps>,
        permits: Permits,
    ) -> Self {
        Self {
            network: profile(ApSecurity::Open, CLIENTS),
            ap: AccessPoint::build(place, config, permits),
            random: Random::Next(0),
            now: 0,
            group_number: 0,
            heard: 0,
            verified: 0,
            did: Vec::new(),
            frame: Vec::new(),
            order: None,
            sent: Vec::new(),
            until: None,
            ask: None,
            out: Vec::new(),
            lane: Lane::Runs,
            asked: Vec::new(),
            watched: Vec::new(),
            starting: None,
            made: None,
            joined: None,
            link: None,
            protection: None,
            switch: None,
            changes: None,
            curve: CurveEngine::Runs,
        }
    }

    /// An access point that serves `security` to at most `limit` clients.
    fn serving(place: &'p mut MaybeUninit<ApRoom<'p>>, security: ApSecurity, limit: usize) -> Self {
        let mut bench = Self::idle(place);
        bench.network = profile(security, limit);
        bench.start();
        bench
    }

    /// Start the network that was given.
    fn start(&mut self) {
        self.ap
            .start(&self.network, channel(6), INTERVAL, &mut self.random)
            .unwrap();
        assert_eq!(self.steps(), "bss starts");
        assert_eq!(self.started(Ok(())), "started");
    }

    /// The start came to `starts`.
    fn started(&mut self, starts: Result<(), NotStarted>) -> String {
        let (_, keys) = self.starting.take().expect("a start is on its way");
        let key = match keys {
            BssKeys::Open => None,
            BssKeys::Ccmp128 { key, .. } => Some(key.vacate().1),
        };
        let starts = match starts {
            Ok(()) => Starts::Started(at(self.now)),
            Err(why) => Starts::Refused(why, leaked()),
        };
        let ticket = BssTickets::of([(); BSS_COMMANDS]).start;
        self.ap
            .bss_ended(BssEnd::Started(ticket, starts, key), at(self.now));
        self.steps()
    }

    /// The interface is empty.
    fn stopped(&mut self) -> String {
        let ticket = BssTickets::of([(); BSS_COMMANDS]).stop;
        self.ap
            .bss_ended(BssEnd::Stopped(ticket, Some(leaked())), at(self.now));
        self.steps()
    }

    /// Carry out every step the machine owes now: what it did, in words.
    fn steps(&mut self) -> String {
        self.steps_on(&mut software())
    }

    fn steps_on<E: Engines>(&mut self, engines: &mut E) -> String {
        for _ in 0..200 {
            let now = at(self.now);
            let lent = ApLent {
                engines: &mut *engines,
                random: &mut self.random,
            };
            let Some(action) = self.ap.poll_action(now, lent) else {
                return core::mem::take(&mut self.did).join(", ");
            };
            let word = match action {
                ApAction::Compute(operation, right) => {
                    let completion = (oer_portable_crypto_software_curve::run(operation), right);
                    match &mut self.curve {
                        CurveEngine::Runs => {
                            self.ap.computed(
                                completion,
                                now,
                                ApLent {
                                    engines: &mut *engines,
                                    random: &mut self.random,
                                },
                            );
                            None
                        }
                        CurveEngine::Holds(held) => {
                            held.push(completion);
                            Some("compute".to_string())
                        }
                    }
                }
                ApAction::Bss(command) => self.command(command),
                ApAction::Client(command) => self.word(command),
                ApAction::Query(command) => {
                    let client = command.client;
                    self.asked.push(client);
                    self.until = Some(command.word.how.until);
                    let index = client.index().get();
                    Some(match command.word.question {
                        Question::Association(transaction) => {
                            let request = SaQuery::Request { transaction };
                            let [_, _, first, second] = request.encode();
                            let identifier = u16::from_le_bytes([first, second]);
                            format!("{index}: question {identifier}")
                        }
                        Question::Agreement(ask) => {
                            self.ask = Some(ask);
                            format!("{index}: asks for {}", ask.tid.value())
                        }
                        Question::Ends(delba) => {
                            let reason = delba.reason.value();
                            format!("{index}: ends {} by {reason}", delba.tid.value())
                        }
                    })
                }
                ApAction::Watch(command) => {
                    self.watched.push((command.client, command.word.of));
                    Some(format!("{}: watches", command.client.index().get()))
                }
                ApAction::Associated { facts, .. } => {
                    self.made = Some(facts);
                    None
                }
                ApAction::Notify(notice) => Some(match notice {
                    ApNotice::Started { zero } => {
                        assert_eq!(zero, at(self.now));
                        "started".to_string()
                    }
                    ApNotice::NotStarted(why) => format!("not started {why:?}"),
                    ApNotice::Stopped => "stopped".to_string(),
                    ApNotice::Switches(switches) => format!("switches {switches:?}"),
                    ApNotice::Joined {
                        client, security, ..
                    } => {
                        self.joined = Some(security);
                        format!("{}: joined", client.get())
                    }
                    ApNotice::Left { client, cause, .. } => {
                        format!("{}: left {cause:?}", client.get())
                    }
                }),
            };
            self.did.extend(word);
        }
        panic!("the machine owes for ever: {:?}", self.did);
    }

    /// Take `command` of the BSS, in words.
    fn command(&mut self, command: BssCommand<(), Block, ModelCaps, CLIENTS>) -> Option<String> {
        match command {
            BssCommand::Frame(ticket, to, mut given) => {
                let tag = self.ap.courier.tag(ticket.at()).expect("the frame is out");
                self.frame = given.mpdu().to_vec();
                let order = *given.order();
                self.order = Some(order);
                self.sent.push(self.frame.clone());
                let mut word = words(tag, to, &order, &self.frame);
                let (block, before, then) = given.into_parts();
                let mut rooms = EmptyRooms::NONE;
                if let Some(key) = before.pairwise {
                    word += " behind its key";
                    rooms.pairwise = Some(key.vacate().1);
                }
                word += match then {
                    Then::Nothing => "",
                    Then::Release => ", then its data",
                    Then::Farewell => ", then more",
                    Then::Unlink => ", then its link's end",
                    Then::Keys(_) => panic!("an access point's keys go before a frame"),
                };
                self.out.push(Out {
                    tag,
                    ticket,
                    block,
                    rooms,
                });
                Some(word)
            }
            BssCommand::Start(_, room, keys) => {
                self.starting = Some((room.vacate().0, keys));
                Some("bss starts".to_string())
            }
            BssCommand::Protection(ticket, protection) => {
                self.protection = Some(protection);
                let end = BssEnd::Protected(ticket, Done::Done);
                self.ap.bss_ended(end, at(self.now));
                None
            }
            BssCommand::Switch(_, switch) => {
                let word = format!("switch to {}", switch.target.get().number());
                self.switch = Some(switch);
                Some(word)
            }
            BssCommand::GroupKey(ticket, key_id, key) => {
                let word = format!("the group goes under {}", key_id.key_id().value());
                self.changes = Some((ticket, key.vacate().1));
                if matches!(self.lane, Lane::Runs) {
                    self.changed();
                }
                Some(word)
            }
            BssCommand::Closes(ticket) => {
                self.ap.bss_ended(BssEnd::Closes(ticket), at(self.now));
                Some("bss closes".to_string())
            }
            BssCommand::Stop(_) => Some("bss stops".to_string()),
        }
    }

    /// The engine changed the group's key.
    fn changed(&mut self) {
        let (ticket, room) = self.changes.take().expect("a change is on its way");
        self.group_number = 0;
        self.ap
            .bss_ended(BssEnd::GroupKeyed(ticket, Done::Done, room), at(self.now));
    }

    /// Take a client's `command`, in words: a reading that is answered at once has none.
    fn word(&mut self, command: ClientCommand<(), CLIENTS>) -> Option<String> {
        let ClientCommand {
            client,
            ticket,
            word,
        } = command;
        let index = client.index().get();
        let holds = matches!(self.lane, Lane::Holds(_));
        let (did, word) = match word {
            ClientWord::Link(room) => {
                let (link, room) = room.vacate();
                self.link = Some(link);
                (
                    Some(format!("{index}: link made")),
                    ClientEndWord::Linked(Done::Done, room),
                )
            }
            ClientWord::Release => (
                Some(format!("{index}: link carries")),
                ClientEndWord::Released(Done::Done),
            ),
            ClientWord::Unlink => (
                Some(format!("{index}: link ended")),
                ClientEndWord::Unlinked,
            ),
            ClientWord::Reads => (
                holds.then(|| format!("{index}: asks")),
                ClientEndWord::Reads(Some(self.reading())),
            ),
            ClientWord::Agreement(tid, agreed) => (
                Some(match agreed {
                    Agreed::Window(window, _) => {
                        format!("{index}: {} has {}", tid.value(), window.get())
                    }
                    Agreed::Nothing => format!("{index}: {} has nothing", tid.value()),
                }),
                ClientEndWord::Agreed,
            ),
        };
        let end = ClientEnd {
            client,
            ticket,
            word,
        };
        match &mut self.lane {
            Lane::Runs => self.ap.client_ended(end, at(self.now)),
            Lane::Holds(held) => held.push(end),
        }
        did
    }

    /// What the engine knows now.
    fn reading(&self) -> ClientReading {
        ClientReading {
            heard: LastHeard {
                frame: at(self.heard),
                verified: at(self.verified),
            },
            group: CcmpPacketNumber::new(self.group_number).unwrap(),
        }
    }

    /// The clients' words end when the test says so.
    fn holds_words(&mut self) {
        self.lane = Lane::Holds(Vec::new());
    }

    /// The words that were held end, and the later ones are held on.
    fn words_end(&mut self) -> String {
        if let Lane::Holds(held) = &mut self.lane {
            for end in core::mem::take(held) {
                self.ap.client_ended(end, at(self.now));
            }
        }
        self.steps()
    }

    /// Take `frame` with `integrity`.
    fn take(&mut self, frame: &[u8], integrity: Integrity) -> ApReceived {
        self.take_on(frame, integrity, &mut software())
    }

    fn take_on<E: Engines>(
        &mut self,
        frame: &[u8],
        integrity: Integrity,
        engines: &mut E,
    ) -> ApReceived {
        self.ap.receive(
            at(self.now),
            frame,
            (integrity, METRIC),
            ApLent {
                engines,
                random: &mut self.random,
            },
        )
    }

    /// Take an open `frame`: what the machine did.
    fn hear(&mut self, frame: &[u8]) -> String {
        // The port gives no protected management frame that it did not verify.
        let protected = frame[0] & 0x0c == 0 && frame[1] & 0x40 != 0;
        let integrity = if protected {
            Integrity::DecryptedAndVerified
        } else {
            Integrity::Unverified
        };
        self.take(frame, integrity);
        self.steps()
    }

    /// The frame of place 0 ended.
    fn ended(&mut self, end: FrameEnd) -> String {
        self.end_of(0, end)
    }

    fn end_of(&mut self, client: usize, end: FrameEnd) -> String {
        self.frame_ends(TxTag::Client(place(client)), end);
        self.steps()
    }

    /// The frame of `tag` came to `end`, when it is on its way.
    fn frame_ends(&mut self, tag: TxTag<CLIENTS>, end: FrameEnd) {
        let Some(at_out) = self.out.iter().position(|out| out.tag == tag) else {
            return;
        };
        let Out {
            ticket,
            block,
            rooms,
            ..
        } = self.out.remove(at_out);
        self.ap
            .bss_ended(BssEnd::Frame(ticket, end, block, rooms), at(self.now));
    }

    fn reply_ended(&mut self) {
        self.frame_ends(TxTag::Reply, FrameEnd::Delivered);
    }

    fn sae_ended(&mut self) {
        self.frame_ends(TxTag::Sae, FrameEnd::Delivered);
    }

    /// The question to the client of place 0 came to `end`.
    fn question_ended(&mut self, end: FrameEnd) -> String {
        let end = QueryEnd {
            client: self.asked.remove(0),
            ticket: (),
            end,
        };
        self.ap.query_ended(end, at(self.now));
        self.steps()
    }

    /// The watch that is out first says `what`.
    fn watch_says(&mut self, what: Watched) -> String {
        let (client, _) = self.watched.remove(0);
        let end = WatchEnd {
            client,
            ticket: (),
            what,
        };
        self.ap.watch_ended(end, at(self.now));
        self.steps()
    }

    /// Bring `client` to an authorized one of place `at_place`.
    fn admit(&mut self, client: &mut Client, at_place: usize) {
        if client.akm == Akm::Sae {
            client.prove(self);
        } else {
            self.hear(&client.authentication());
            self.end_of(at_place, FrameEnd::Delivered);
        }
        self.hear(&client.association());
        self.end_of(at_place, FrameEnd::Delivered);
        client.learn(&self.frame);
        self.end_of(at_place, FrameEnd::Delivered);
        self.hear(&client.message2());
        self.end_of(at_place, FrameEnd::Delivered);
        assert_eq!(
            self.hear(&client.message4()),
            format!("{at_place}: link carries, {at_place}: joined")
        );
    }

    /// The state of place `client`, as the tests' tables name it.
    fn state(&self, client: usize) -> &'static str {
        match &self.ap.places[client].client {
            super::Client::Free => "free",
            super::Client::Authenticated(_) => "authenticated",
            super::Client::Associating(_) => "associating",
            super::Client::Handshaking(client) => match (client.handshake.ptk(), client.step) {
                (None, _) => "m1",
                (Some(_), Exchanging::Asked(_)) => "asked",
                (Some(_), _) => "m3",
            },
            super::Client::Authorized(_) => "authorized",
            super::Client::Leaving(_) | super::Client::Left(..) => "leaving",
        }
    }
}

fn place(client: usize) -> Index<CLIENTS> {
    Index::new(client).unwrap()
}

/// A frame the machine sends, in words.
fn words(tag: TxTag<CLIENTS>, to: FrameTo<CLIENTS>, order: &FrameOrder, bytes: &[u8]) -> String {
    let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let whom = match tag {
        TxTag::Client(client) => format!("{}: ", client.get()),
        TxTag::Reply => "reply: ".to_string(),
        TxTag::Sae => "sae: ".to_string(),
    };
    if let FrameTo::Client(client) = to {
        assert_eq!(tag, TxTag::Client(client.index()));
    }
    assert_eq!(bytes[22..24], [0; 2], "the engine numbers it");
    let protected = bytes[1] & 0x40 != 0;
    assert_eq!(protected, order.sealed == FrameProtection::Protected);
    if protected {
        // Room for the CCMP header, which the engine fills.
        assert!(matches!(to, FrameTo::Client(_)), "a key is of a link");
        assert_eq!(bytes[24..32], [0; 8]);
        if let FrameClass::Eapol(_, qos) = order.class {
            assert_eq!(qos == PeerQos::Qos, bytes[0] == 0x88, "the class says it");
            let key = message(bytes);
            let key = EapolKeyFrame::parse(&key).unwrap();
            assert_eq!(key.message(), EapolKeyMessage::GroupMessage1);
            return format!("{whom}protected g1 #{}", key.replay_counter().get());
        }
        let what = match (bytes[0], &bytes[32..]) {
            (0xa0, [reason, 0]) => format!("disassociation {reason}"),
            (0xc0, [reason, 0]) => format!("deauthentication {reason}"),
            (0xd0, [8, 0, first, second]) => {
                format!("query {}", u16::from_le_bytes([*first, *second]))
            }
            (0xd0, [8, 1, first, second]) => {
                format!("answer {}", u16::from_le_bytes([*first, *second]))
            }
            other => panic!("an unexpected protected frame {other:?}"),
        };
        return format!("{whom}protected {what}");
    }
    if let FrameClass::Eapol(_, qos) = order.class {
        assert_eq!(qos == PeerQos::Qos, bytes[0] == 0x88, "the class says it");
    }
    let what = match bytes[0] {
        0xb0 if word(24) == 3 => format!(
            "{} {}",
            if word(26) == 1 { "commit" } else { "confirm" },
            word(28)
        ),
        0xb0 => format!("authentication {}", word(28)),
        0x10 => format!("association {}", word(26)),
        0x30 => format!("reassociation {}", word(26)),
        0xa0 => format!("disassociation {}", word(24)),
        0xc0 => format!("deauthentication {}", word(24)),
        0x08 | 0x88 => {
            let key = message(bytes);
            let key = EapolKeyFrame::parse(&key).unwrap();
            let name = if key.key_info().mic() { "m3" } else { "m1" };
            format!("{name} #{}", key.replay_counter().get())
        }
        other => panic!("an unexpected frame {other:#x}"),
    };
    format!("{whom}{what}")
}

/// The EAPOL packet of a data frame the access point sent.
fn message(bytes: &[u8]) -> Vec<u8> {
    assert_eq!(bytes[1] & 0x03, 0x02, "a From-DS frame");
    // A QoS Control field lies before the LLC/SNAP of QoS Data, and the CCMP header of a protected one.
    let qos = if bytes[0] == 0x88 { 2 } else { 0 };
    let ccmp = if bytes[1] & 0x40 == 0 { 0 } else { 8 };
    let payload = 32 + qos + ccmp;
    assert_eq!(bytes[payload - 2..payload], EtherType::EAPOL.octets());
    bytes[payload..].to_vec()
}

/// The other side: one station with its own numbers and keys.
struct Client {
    address: [u8; 6],
    sequence: u16,
    /// Its SNonce, another for each station.
    nonce: [u8; 32],
    anonce: Option<Nonce>,
    /// The counter of the message it answers.
    replay: u64,
    pmk: Pmk,
    rsn: Vec<u8>,
    rsnxe: Vec<u8>,
    /// Which element of the access point's it names.
    selection: Option<RsnVariant>,
    /// The other elements of its request.
    more: Vec<u8>,
    akm: Akm,
    /// Its SAE exchanges until now, each with other random numbers.
    exchanges: u8,
    method: SaePwe,
    /// The PMKID of its last SAE exchange.
    pmkid: [u8; 16],
    /// The packet number of its last protected management frame.
    packet: u64,
}

impl Client {
    fn new(last: u8) -> Self {
        Self {
            address: [0x02, 0, 0, 0, 0, last],
            sequence: 0,
            nonce: [last; 32],
            anonce: None,
            replay: 0,
            pmk: Pmk::from_bytes(PMK),
            rsn: RSN.to_vec(),
            rsnxe: Vec::new(),
            selection: None,
            more: Vec::new(),
            akm: Akm::Psk,
            exchanges: 0,
            method: SaePwe::HashToElement,
            pmkid: [0; 16],
            packet: 0,
        }
    }

    /// A client of a WPA3 network.
    fn wpa3(last: u8) -> Self {
        Self {
            pmk: Pmk::from_bytes([0; 32]),
            rsn: RSN3.to_vec(),
            rsnxe: RSNXE3.to_vec(),
            akm: Akm::Sae,
            ..Self::new(last)
        }
    }

    /// A client of a WPA2 network that is able to protect its management frames.
    fn able(last: u8) -> Self {
        let mut rsn = RSN;
        rsn[20] = 0x80;
        Self {
            rsn: rsn.to_vec(),
            ..Self::new(last)
        }
    }

    /// The same by SHA-256.
    fn sha256(last: u8) -> Self {
        let mut client = Self::able(last);
        client.rsn[19] = 6;
        client.akm = Akm::PskSha256;
        client
    }

    /// The same client, which reads the elements that override and names `variant`.
    fn naming(self, variant: RsnVariant) -> Self {
        let mut nonce = self.nonce;
        nonce[26..].copy_from_slice(&SNONCE_COOKIE);
        Self {
            nonce,
            selection: Some(variant),
            ..self
        }
    }

    /// Whether its element says that it is able to protect its management frames.
    fn protects(&self) -> bool {
        self.rsn[20] & 0x80 != 0
    }

    /// An SAE Authentication frame.
    fn sae(&mut self, transaction: u8, status: u8, body: &[u8]) -> Vec<u8> {
        let mut frame = vec![3, 0, transaction, 0, status, 0];
        frame.extend_from_slice(body);
        self.management(11, &frame)
    }

    /// Its Commit frame, of random numbers it has not used.
    fn commit(&mut self) -> (SaeCommitted, Vec<u8>) {
        self.exchanges += 1;
        let (local, peer) = (Eui48::new(self.address), Eui48::new(AP));
        let credential = credential();
        let mut random = Random::Next(self.address[5] ^ self.exchanges << 5);
        let mut committing =
            SaeCommitting::new(&credential, self.method, (local, peer), &mut software()).unwrap();
        let commit = loop {
            let completion =
                oer_portable_crypto_software_curve::run(committing.operation(&credential).unwrap());
            match committing
                .completed(completion, &credential, (&mut software(), &mut random))
                .unwrap()
            {
                Progress::Next(next) => committing = next,
                Progress::Done(commit) => break commit,
            }
        };
        let mut body = [0; 98];
        let length = commit
            .values()
            .encode(
                oer_protocols_ieee80211_wire::sae::SaeCommitBeside::nameless(self.method, None),
                &mut body,
            )
            .unwrap()
            .len();
        let status = match self.method {
            SaePwe::HashToElement => 126,
            SaePwe::HuntingAndPecking => 0,
        };
        let frame = self.sae(1, status, &body[..length]);
        (commit, frame)
    }

    /// The keys of `commit` and the access point's Commit `frame`.
    fn keys(&self, commit: SaeCommitted, frame: &[u8]) -> SaeKeys {
        let theirs = SaeOfferedCommit::parse(&frame[30..], self.method).unwrap();
        let claim = commit.offered(theirs, &mut software()).unwrap();
        let mut keying = commit.keying(claim);
        loop {
            let operation = keying.operation(&commit).unwrap();
            let completion = oer_portable_crypto_software_curve::run(operation);
            let keys = keying.completed(&commit, completion, &mut software());
            if let Some(keys) = keys.unwrap() {
                return keys;
            }
        }
    }

    /// Prove itself by SAE: what the machine did, the access point's Confirm
    /// the last.
    fn prove(&mut self, bench: &mut Bench<'_>) -> String {
        let (commit, frame) = self.commit();
        let mut did = bench.hear(&frame);
        let keys = self.keys(commit, &bench.frame);
        bench.sae_ended();
        let confirm = self.sae(2, 0, &keys.own_confirm(1, &mut software()).done());
        did = format!("{did}, {}", bench.hear(&confirm));
        if did.ends_with("confirm 0") {
            assert_eq!(
                keys.verify_peer_confirm(&bench.frame[30..], &mut software()),
                Ok(1)
            );
            self.pmk = keys.pmk().duplicate();
            self.pmkid = *keys.pmkid().octets();
        }
        bench.sae_ended();
        did
    }

    /// A management frame of `subtype` under its pairwise key and the next
    /// packet number, as the port gives it: opened, its CCMP header before it.
    fn protected(&mut self, subtype: u8, body: &[u8]) -> Vec<u8> {
        self.packet += 1;
        let number = CcmpPacketNumber::new(self.packet).unwrap();
        let mut inner = CcmpHeader::new(number, CcmpKeyId::PAIRWISE)
            .encode()
            .to_vec();
        inner.extend_from_slice(body);
        let mut frame = self.management(subtype, &inner);
        frame[1] |= 0x40;
        frame
    }

    /// Its SA Query Request, or its Response to `identifier`.
    fn sa_query(&mut self, action: u8, identifier: u16) -> Vec<u8> {
        let [first, second] = identifier.to_le_bytes();
        self.protected(13, &[8, action, first, second])
    }

    fn individual(&self) -> IndividualAddress {
        IndividualAddress::new(Eui48::new(self.address)).unwrap()
    }

    /// Learn the ANonce and the counter of the message `bytes`.
    fn learn(&mut self, bytes: &[u8]) {
        let message = message(bytes);
        let key = EapolKeyFrame::parse(&message).unwrap();
        self.anonce = Some(key.nonce());
        self.replay = key.replay_counter().get();
    }

    fn ptk(&self) -> Ptk {
        self.pmk
            .derive_ptk(
                self.akm,
                PtkContext {
                    authenticator_address: Eui48::new(AP),
                    supplicant_address: Eui48::new(self.address),
                    authenticator_nonce: self.anonce.unwrap(),
                    supplicant_nonce: Nonce::new(self.nonce),
                },
                &mut software(),
            )
            .done()
    }

    /// A management frame of `subtype` under the next sequence number.
    fn management(&mut self, subtype: u8, body: &[u8]) -> Vec<u8> {
        self.sequence += 1;
        let mut frame = vec![subtype << 4, 0, 0, 0];
        for address in [AP, self.address, AP] {
            frame.extend_from_slice(&address);
        }
        frame.extend_from_slice(&(self.sequence << 4).to_le_bytes());
        frame.extend_from_slice(body);
        frame
    }

    fn authentication(&mut self) -> Vec<u8> {
        self.management(11, &[0, 0, 1, 0, 0, 0])
    }

    /// The elements of its association requests, `rsn` its RSN element.
    fn elements(rsn: &[u8]) -> Vec<u8> {
        let mut elements = vec![0, u8::try_from(SSID.len()).unwrap()];
        elements.extend_from_slice(SSID);
        elements.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
        elements.extend_from_slice(&[50, 4, 0x30, 0x48, 0x60, 0x6c]);
        elements.extend_from_slice(rsn);
        elements
    }

    /// An Association Request with `elements`, its Privacy bit as they say.
    fn association_with(&mut self, elements: &[u8]) -> Vec<u8> {
        let privacy = if elements
            .windows(2)
            .any(|e| e == [0x30, 20] || e == [0x30, 26] || e == [0x30, 42])
        {
            0x10
        } else {
            0
        };
        let mut body = vec![0x21 | privacy, 0x04, 10, 0];
        body.extend_from_slice(elements);
        self.management(0, &body)
    }

    fn association(&mut self) -> Vec<u8> {
        let selection = self.selection.map(RsnVariant::selection);
        let selection = selection.as_ref().map_or(&[][..], |element| element);
        let more = [&self.rsn[..], &self.rsnxe, &self.more, selection].concat();
        self.association_with(&Self::elements(&more))
    }

    fn reassociation(&mut self) -> Vec<u8> {
        let mut body = vec![0x31, 0x04, 10, 0];
        body.extend_from_slice(&AP);
        body.extend_from_slice(&Self::elements(&[&self.rsn[..], &self.rsnxe].concat()));
        self.management(2, &body)
    }

    /// A To-DS data frame of `ether_type`.
    fn data(&self, ether_type: EtherType, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x08, 0x01, 0, 0];
        for address in [AP, self.address, AP] {
            frame.extend_from_slice(&address);
        }
        frame.extend_from_slice(&[0x10, 0, 0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend_from_slice(&ether_type.octets());
        frame.extend_from_slice(payload);
        frame
    }

    fn eapol(&self, frame: RsnTxFrame<512>) -> Vec<u8> {
        let signed = frame.authenticate(&self.ptk(), &mut software()).unwrap();
        self.data(EtherType::EAPOL, signed.as_bytes())
    }

    /// Message 2 naming `rsn` as its association's element.
    fn message2_naming(&self, rsn: &[u8]) -> Vec<u8> {
        let ies = OwnedAssociationSecurityIes::<128>::try_copy(rsn, &self.rsnxe).unwrap();
        let ies = match self.selection {
            None => ies,
            Some(variant) => ies.selecting(variant).unwrap(),
        };
        self.eapol(
            RsnTxFrame::message2_with_security_ies(
                self.akm,
                Eui48::new(AP),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(self.replay),
                Nonce::new(self.nonce),
                oer_protocols_ieee80211_core_security_rsn::frames::SecureBit::Clear,
                &ies,
            )
            .unwrap(),
        )
    }

    fn message2(&self) -> Vec<u8> {
        self.message2_naming(&self.rsn)
    }

    /// Message 4 to the message after Message 2's: the first Message 3.
    fn message4(&self) -> Vec<u8> {
        self.message4_to(self.replay + 1)
    }

    fn message4_to(&self, counter: u64) -> Vec<u8> {
        self.eapol(
            RsnTxFrame::message4(
                self.akm,
                Eui48::new(AP),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
            )
            .unwrap(),
        )
    }
}

/// `frame` with its last octet changed: an EAPOL packet's MIC fails.
fn forged(mut frame: Vec<u8>) -> Vec<u8> {
    // The MIC lies at octet 81 of the EAPOL packet, which follows 32 octets.
    frame[32 + 81] ^= 1;
    frame
}
