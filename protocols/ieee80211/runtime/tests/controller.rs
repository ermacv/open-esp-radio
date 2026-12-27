//! The radio's controller over the real lanes, with a level at their other end that takes one command,
//! or stops by itself, between any two reads of a turn.
//!
//! The level and the air are the test's: it runs, moves, halts and releases as the radio's lane says, does
//! what the station's commands ask, and answers its frames as an open network of one access point does.
//! What is real is the order in which a turn reads, the lanes and all that the controller is made of.

use std::boxed::Box;
use std::collections::VecDeque;
use std::vec::Vec;

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::num::{NonZeroU8, NonZeroU16};
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer_portable_crypto_contracts_engine::Aes128Key;
use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_crypto_modes::rfc3394::wrap;
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_portable_memory_hand_over::{Circulation, Ends, generation};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Set;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterPool, Channel, ChannelWidth, FrameRoom, FrontLength, LinkMetric, PhyFormat, RxEvidence,
    RxHead, RxMeta, RxMetadata, SignalMetadata, StationChannel, SupportedChannel, VifRole, Width,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicy, StationPlaces};
use oer_protocols_ieee80211_core_controller::permission::{Permission, kind};
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy, RetryPolicyValues};
use oer_protocols_ieee80211_core_controller::station::{
    Connected, StationAlone, StationAsk, StationFailure, StationParts, StationPolicy,
    StationRefusal, StationRefused, StationTold,
};
use oer_protocols_ieee80211_core_controller::{Command, Controller, Permissions, Retired, Roles};
use oer_protocols_ieee80211_core_datapath::engine::{
    Done, EmptyRooms, EndWord, FrameEnd, FrameKeys, FrameOf, Readers, STATION_COMMANDS,
    StationTickets, StationWord, Then, Unsent,
};
use oer_protocols_ieee80211_core_datapath::heard::{Class, Heard, Shares, UnitDesk, Units};
use oer_protocols_ieee80211_core_installation::Unreached;
use oer_protocols_ieee80211_core_installation::keeper::{
    NotMoved, NotStarted, RADIO_TICKETS, RadioAnswer, RadioCommand, RadioEndWord, RadioEnded,
    RadioTickets, RadioWord,
};
use oer_protocols_ieee80211_core_installation::mover::Move;
use oer_protocols_ieee80211_core_roles_sta::association::{StaHePower, StaPhyRequest};
use oer_protocols_ieee80211_core_roles_sta::join::association::StaAssociationPolicy;
use oer_protocols_ieee80211_core_roles_sta::join::sae::StaSaePolicy;
use oer_protocols_ieee80211_core_roles_sta::link_monitor::StaLinkPolicy;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    GroupCapacity, STA_FRAME_CAPACITY, ScanChannel, ScanChannels, ScanEnds, StaConfig,
    StaDisconnectReason, StaProfile, StaRxError, StaSecurity, StaTypes, Station, StationPermits,
    StationResources,
};
use oer_protocols_ieee80211_core_roles_sta::policy::{StaPolicy, StaPolicyValues};
use oer_protocols_ieee80211_core_roles_sta::request::StationListenInterval;
use oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData;
use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_security_rsn::{Pmk, PtkContext};
use oer_protocols_ieee80211_runtime::controller::{
    Above, Beside, Lanes, StationLanes, UnitLane as Lies, turn,
};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::{radio, station};
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::address::OwnAddress;
use oer_protocols_ieee80211_wire::eapol::{Nonce, ReplayCounter};
use oer_protocols_ieee80211_wire::power::{Dbm, Decibels};
use oer_protocols_ieee80211_wire::rates::SupportedRate;
use oer_protocols_ieee80211_wire::security::rsn::Akm;
use oer_protocols_ieee80211_wire::station::{
    AssociationCapabilities, HeUlMuPowerCapability, HtCapabilityElements, StaPowerCapability,
};
use oer_protocols_radio_contracts_installation::{Child, LocalId, Root, branded};

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
const BSSID: [u8; 6] = [2, 0, 0, 0, 0, 2];
const SSID: &[u8] = b"open-net";
/// The network's channel, the second of the station's two.
const NETWORK_ON: u8 = 6;
const UNITS: usize = 4;

type Pools = (ArbiterPool, ());
type Installation<'id> = Root<LocalId<'id>>;
type On = StationChannel<ModelCaps>;
type PortOn = SupportedChannel<ModelCaps>;

/// A frame's room, of no port.
struct Block(Vec<u8>);

impl FrameRoom for Block {
    fn front(&self) -> FrontLength {
        FrontLength::ZERO
    }
    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// The metadata of a port that measures every frame's signal.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Measured(RxMeta);

impl RxMetadata for Measured {
    fn common(&self) -> &RxMeta {
        &self.0
    }
}

impl SignalMetadata for Measured {
    fn link_metric(&self) -> LinkMetric {
        LinkMetric::new(Dbm::new(-40), Dbm::new(-95))
    }
}

type Brand<'b> = core::marker::PhantomData<fn(&'b ()) -> &'b ()>;

struct Types<'id, 's>(Brand<'id>, Brand<'s>);

impl<'id, 's> StaTypes for Types<'id, 's> {
    type ArbiterPath = Child<Installation<'id>, 0>;
    type ConfigurationPath = Child<Installation<'id>, 1>;
    type Ticket = station::StationTicket<'s>;
    type Block = Block;
    type RxMeta = Measured;
}

type Alone<'r, 'id, 's> = StationAlone<'r, 'id, Types<'id, 's>, On>;

fn ms(millis: u32) -> Duration {
    Duration::from_millis(millis)
}

fn leaked<T>() -> &'static mut MaybeUninit<T> {
    Box::leak(Box::new(MaybeUninit::uninit()))
}

fn channel(number: u8) -> Channel {
    Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap()
}

const POLICY: StaPolicy = match StaPolicy::new(StaPolicyValues {
    authentication: Duration::from_millis(500),
    authentications: NonZeroU8::MIN,
    association: StaAssociationPolicy {
        answer: Duration::from_millis(500),
        retry: Duration::from_millis(160),
        comeback: oer_protocols_ieee80211_wire::tsf::ComebackTime::new(5_000),
        comeback_margin: oer_protocols_ieee80211_wire::tsf::ComebackTime::new(100),
    },
    sae: StaSaePolicy {
        commit: Duration::from_secs(4),
        confirm: Duration::from_secs(2),
    },
    message1: Duration::from_secs(3),
    message3: Duration::from_secs(6),
    sa_query: SaQueryNumbers {
        retry: Duration::from_millis(200),
        timeout: Duration::from_millis(1_024),
    },
    frame: Duration::from_secs(5),
    link: StaLinkPolicy {
        // The test says when a link is lost.
        silence: Duration::from_micros(u64::MAX),
        answered: Duration::from_secs(3),
        probe: Duration::from_millis(500),
        probes: NonZeroU8::MIN,
        directed: 1,
    },
}) {
    Ok(policy) => policy,
    Err(_) => panic!("every time is some time"),
};

const fn retry(attempts: Attempts) -> RetryPolicy {
    match RetryPolicy::new(RetryPolicyValues {
        attempts,
        first: Duration::from_millis(100),
        longest: Duration::from_millis(400),
    }) {
        Ok(policy) => policy,
        Err(_) => panic!("the values are a policy"),
    }
}

static ENDLESS: RetryPolicy = retry(Attempts::Endless);
/// More than the failures that a search makes: each spends one attempt.
static ENOUGH: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(4).unwrap()));
static TWICE: RetryPolicy = retry(Attempts::AtMost(NonZeroU16::new(2).unwrap()));
/// The same with a pause in which a test may do something.
static SLOWLY: RetryPolicy = match RetryPolicy::new(RetryPolicyValues {
    attempts: Attempts::AtMost(NonZeroU16::new(2).unwrap()),
    first: Duration::from_secs(10),
    longest: Duration::from_secs(10),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};
/// The pause behind a link that stood.
const BEHIND_A_LINK: Duration = Duration::from_millis(30);

/// What a test has happen, each once the last came to rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Do {
    Connect,
    Disconnect,
    Scan,
    ShutDown,
    /// The network is on the air, or gone.
    Network(bool),
    /// The access point takes every Authentication, or refuses it.
    Admits(bool),
    /// The access point sends the station away.
    Farewell,
    /// The port needs a stop.
    Stops,
    /// The next so many starts of the radio fail.
    StartsFail(u8),
    /// The application names its network, or one that is nowhere.
    Names(bool),
    /// Nothing but this time.
    Waits(u32),
}

/// What the level does between two reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Act {
    /// It takes the next command of the radio's lane.
    Radio,
    /// The next one of the station's.
    Station,
    /// The port needs a stop.
    Stops,
}

/// What a run showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    Linked,
    GivenUp(StationFailure),
    Replaced,
    Disconnected,
    Scanned { whole: bool },
    LinkedAgain,
    Interrupted { after: Duration },
    Down,
    Refused(StationRefusal),
    Retired,
}

struct Plan<'p> {
    script: &'p [Do],
    policy: &'static RetryPolicy,
    /// What the level does at the cuts of these numbers, beside all that it does behind each turn.
    cuts: &'p [(usize, Act)],
    pace: Pace,
    network: Network,
}

/// How the network protects its links.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Network {
    Open,
    /// WPA2 with a key that both sides have: a link stands as the handshake's last message was
    /// delivered, which an end of the station's lane says.
    Wpa2,
}

/// What the level does behind a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pace {
    /// All that it was asked.
    Whole,
    /// One thing: every other end is late.
    One,
}

#[derive(Debug, Default)]
struct Shown {
    told: Vec<Told>,
    /// The runs that the radio was asked for, by their channel.
    runs: Vec<u8>,
    cuts: usize,
    linked: bool,
    on: bool,
    /// Whether the application wants a link still, by what it asked and was told.
    wanted: bool,
    opened: usize,
}

/// The radio's level, and the air around it.
struct Level<'p, 'r, 's, 'u> {
    radio: radio::RadioEnd<'p, 'r, PortOn>,
    station: station::RadioEnd<'p, 's, Block, ModelCaps>,
    units: RadioUnits<'p, 'u, Vec<u8>, Measured, 1, UNITS>,
    on: Option<Channel>,
    run: Option<radio::RadioTicket<'r>>,
    released: bool,
    linked: bool,
    is: Network,
    network: bool,
    admits: bool,
    starts_fail: u8,
    runs: Vec<u8>,
    /// It gave something between two reads, for which the controller is to be woken.
    woke: bool,
    /// How many handshakes were over with a delivered Message 4: each made a link, which stands as that
    /// end is read.
    opened: usize,
}

impl Level<'_, '_, '_, '_> {
    /// The run is over: its ticket goes up in front of what ended it.
    fn over(&mut self) {
        if let Some(ticket) = self.run.take() {
            self.radio.ends.raise(ticket, RadioEndWord::RunOver);
        }
        self.on = None;
        self.linked = false;
    }

    fn acts(&mut self, act: Act) -> bool {
        match act {
            Act::Radio => self.takes_radio(),
            Act::Station => self.takes_station(),
            Act::Stops => {
                let runs = self.on.is_some();
                if runs {
                    self.over();
                }
                runs
            }
        }
    }

    fn takes_radio(&mut self) -> bool {
        let Some((ticket, word)) = self.radio.commands.receive() else {
            return false;
        };
        assert!(!self.released, "nothing is asked of a released radio");
        let answer = match word {
            RadioWord::RunsTicket => {
                assert!(self.run.is_none(), "one run at a time");
                self.run = Some(ticket);
                return self.takes_radio();
            }
            RadioWord::Run(on) => {
                assert!(self.on.is_none(), "a run is asked of a stopped radio");
                self.runs.push(on.channel().number());
                if self.starts_fail != 0 {
                    self.starts_fail -= 1;
                    self.over();
                    RadioAnswer::NotStarted(NotStarted::Unreached(Unreached::Interrupted))
                } else {
                    self.on = Some(on.channel());
                    RadioAnswer::Started
                }
            }
            RadioWord::Move(_) if self.on.is_none() => RadioAnswer::NotMoved(NotMoved::NoRun),
            RadioWord::Move(Move::Home { to, .. }) => {
                self.on = Some(to.channel());
                RadioAnswer::Moved { next_beacon: None }
            }
            // It went and came home.
            RadioWord::Move(Move::Station { .. } | Move::Bss(_)) => {
                RadioAnswer::Moved { next_beacon: None }
            }
            RadioWord::Halt => {
                assert!(!self.linked, "a halt under a link");
                assert!(
                    self.station.commands.receive().is_none(),
                    "a halt with a command of the station's out"
                );
                self.over();
                RadioAnswer::Halted
            }
            RadioWord::Release(_) => {
                assert!(self.on.is_none(), "a release of a running radio");
                assert!(
                    self.station.commands.receive().is_none(),
                    "a release with a command of the station's out"
                );
                self.released = true;
                RadioAnswer::Released
            }
        };
        self.radio.ends.raise(ticket, RadioEndWord::Answer(answer));
        true
    }

    fn takes_station(&mut self) -> bool {
        let Some((ticket, word)) = self.station.commands.receive() else {
            return false;
        };
        assert!(!self.released, "nothing is asked of a released radio");
        let runs = self.on.is_some();
        let done = if runs { Done::Done } else { Done::Stopped };
        let sent = if runs {
            FrameEnd::Delivered
        } else {
            FrameEnd::NotSent(Unsent::Stopped)
        };
        let end = match word {
            StationWord::Frame(mut given) => {
                let mpdu = given.mpdu().to_vec();
                let (block, before, then) = given.into_parts();
                self.opened += usize::from(runs && matches!(then, Then::Release));
                let after = match then {
                    Then::Keys(keys) => keys,
                    _ => FrameKeys::NONE,
                };
                if runs {
                    self.answers(&mpdu);
                }
                let (pairwise, group) = (
                    before.pairwise.or(after.pairwise),
                    before.group.or(after.group),
                );
                let rooms = EmptyRooms {
                    pairwise: pairwise.map(|room| room.vacate().1),
                    group: group.map(|room| room.vacate().1),
                };
                EndWord::Frame(sent, block, rooms)
            }
            StationWord::Ask(_) => EndWord::Asked(sent),
            StationWord::Agreement(..) => EndWord::Agreed(),
            StationWord::Link(room) => {
                self.linked = runs;
                // EAPOL is of a link: an access point repeats a Message 1 that came before it.
                if runs && self.is == Network::Wpa2 {
                    self.lands(message1());
                }
                EndWord::Linked(done, room.vacate().1)
            }
            StationWord::Unlink() => {
                self.linked = false;
                EndWord::Unlinked()
            }
            StationWord::Release(_) => EndWord::Released(done),
            StationWord::Rest() => EndWord::Rested(done),
            StationWord::Receive(..) => EndWord::Receives(done),
            StationWord::He(_) => EndWord::He(done),
            StationWord::Is(..) => EndWord::Is(sent),
            StationWord::Stop() => {
                self.linked = false;
                EndWord::Stopped()
            }
        };
        self.station.ends.raise(ticket, end);
        true
    }

    /// The network's answer to a frame of the station's.
    fn answers(&mut self, mpdu: &[u8]) {
        if !self.network || self.on.map(Channel::number) != Some(NETWORK_ON) {
            return;
        }
        match mpdu[0] {
            0x40 => self.beacon(),
            0xb0 => {
                let mut answer = from_the_network(0xb0);
                let status = u8::from(!self.admits);
                answer.extend([0, 0, 2, 0, status, 0]);
                self.lands(answer);
            }
            0x00 => {
                let mut answer = from_the_network(0x10);
                let privacy = if self.is == Network::Wpa2 { 0x10 } else { 0 };
                answer.extend([0x21 | privacy, 0x04, 0, 0, 0x2a, 0xc0]);
                self.lands(answer);
            }
            // Message 2 is answered with Message 3, and Message 4 with nothing.
            0x08 if mpdu[24 + 8 + 5] & 0x02 == 0 => self.lands(message3()),
            _ => {}
        }
    }

    fn beacon(&mut self) {
        let mut beacon = from_the_network(0x80);
        beacon[4..10].copy_from_slice(&[0xff; 6]);
        beacon.extend([0; 8]);
        let privacy = if self.is == Network::Wpa2 { 0x10 } else { 0 };
        beacon.extend([100, 0, 1 | privacy, 0, 0, SSID.len() as u8]);
        beacon.extend_from_slice(SSID);
        beacon.extend([1, 4, 0x82, 0x84, 0x8b, 0x96, 3, 1, NETWORK_ON]);
        if self.is == Network::Wpa2 {
            beacon.extend(RSN);
        }
        self.lands(beacon);
    }

    fn farewell(&mut self) {
        let mut farewell = from_the_network(0xc0);
        farewell.extend([3, 0]);
        self.lands(farewell);
    }

    /// A frame goes up, when a ticket is home for it.
    fn lands(&mut self, frame: Vec<u8>) {
        self.units.take_read();
        let on = self.on.expect("the radio hears as it runs");
        let mut meta = RxMeta::unavailable(on);
        meta.rssi_dbm = RxEvidence::HardwareObserved(Dbm::new(-40));
        meta.noise_floor_dbm = RxEvidence::HardwareObserved(Dbm::new(-95));
        let head = RxHead::of(&frame).expect("it has a head");
        let from = Eui48::new(BSSID);
        let Some(ticket) = self
            .units
            .desk
            .take(Class::Stranger, from, VifRole::Station)
        else {
            return;
        };
        let of = FrameOf::Stranger(Readers::One(VifRole::Station));
        let unit = Heard::new((of, Class::Stranger), (head, Measured(meta)), frame, ticket);
        self.units.give(unit);
    }
}

/// The header of a frame of the network's to the station.
fn from_the_network(control: u8) -> Vec<u8> {
    let mut frame = std::vec![control, 0, 0, 0];
    for address in [OWN, BSSID, BSSID] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
    frame
}

const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
const PMK: [u8; 32] = [7; 32];
const ANONCE: Nonce = Nonce::new([4; 32]);
/// What [`Same`] draws.
const SNONCE: Nonce = Nonce::new([3; 32]);

fn eapol(message: &[u8]) -> Vec<u8> {
    let mut frame = from_the_network(0x08);
    frame[1] = 0x02;
    frame.extend([0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e]);
    frame.extend_from_slice(message);
    frame
}

fn message1() -> Vec<u8> {
    let counter = ReplayCounter::new(1);
    let message = RsnTxFrame::<512>::message1(Akm::Psk, Eui48::new(OWN), counter, ANONCE);
    eapol(message.unwrap().as_bytes())
}

fn message3() -> Vec<u8> {
    let ptk = Pmk::from_bytes(PMK).derive_ptk(
        Akm::Psk,
        PtkContext {
            authenticator_address: Eui48::new(BSSID),
            supplicant_address: Eui48::new(OWN),
            authenticator_nonce: ANONCE,
            supplicant_nonce: SNONCE,
        },
    );
    let mut plain = RSN.to_vec();
    plain.extend([0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
    plain.extend([0x99; 16]);
    plain.extend([0xdd, 0]);
    let mut data = RsnKeyData::new();
    let data = data.plaintext(&plain).unwrap();
    let kek = Aes128Key::copy_from(ptk.kek().as_bytes());
    let Ok(()) = wrap(&mut SoftwareAes128, &kek, data) else {
        panic!("the key data is whole blocks");
    };
    let message = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(OWN),
        ReplayCounter::new(2),
        ANONCE,
        [0; 8],
        data,
    );
    let message = message.unwrap().authenticate(&ptk, &mut SoftwareAes128);
    eapol(message.unwrap().as_bytes())
}

/// The lanes of a turn, which the level cuts between any two uses.
struct Cut<'x, 'y, 'p, 'r, 's, 'u, L> {
    lanes: L,
    level: &'x mut Level<'p, 'r, 's, 'u>,
    cuts: &'y [(usize, Act)],
    at: &'x mut usize,
}

impl<L> Cut<'_, '_, '_, '_, '_, '_, L> {
    fn cut(&mut self) {
        let at = *self.at;
        *self.at += 1;
        for (_, act) in self.cuts.iter().filter(|(cut, _)| *cut == at) {
            self.level.woke |= self.level.acts(*act);
        }
    }
}

impl<'id, R: Roles<'id>, T, L: Lanes<'id, R, T>> Lanes<'id, R, T>
    for Cut<'_, '_, '_, '_, '_, '_, L>
{
    const UNITS: usize = L::UNITS;

    fn radio_ended(&mut self) -> Option<RadioEnded<T>> {
        self.cut();
        self.lanes.radio_ended()
    }
    fn role_ended(&mut self) -> Option<R::Ended> {
        self.cut();
        self.lanes.role_ended()
    }
    fn unit(&mut self, read: impl FnOnce(R::Unit<'_>)) -> Lies {
        self.cut();
        self.lanes.unit(read)
    }
    fn ask_radio(
        &mut self,
        command: RadioCommand<T, oer_protocols_ieee80211_core_controller::PortChannel<R::Channel>>,
    ) {
        self.lanes.ask_radio(command);
        self.cut();
    }
    fn order(&mut self, order: R::Order) {
        self.lanes.order(order);
        self.cut();
    }
}

/// The application: its permissions, what it asks next and what it was told.
struct Application<'id, T, P> {
    connect: Option<Permission<'id, kind::Connect>>,
    disconnect: Option<Permission<'id, kind::Disconnect>>,
    scan: Option<Permission<'id, kind::Scan>>,
    shutdown: Option<Permission<'id, kind::Shutdown>>,
    asks: VecDeque<Do>,
    told: Vec<Told>,
    now: Instant,
    wanted: bool,
    retired: Option<Retired<'id, T, P>>,
}

impl<'id, T, P> Application<'id, T, P> {
    fn tells(&mut self, told: Told) {
        if matches!(told, Told::GivenUp(_) | Told::Down) {
            self.wanted = false;
        }
        self.told.push(told);
    }
}

impl<'r, 'id, 's, T> Above<'id, Alone<'r, 'id, 's>, T, Infallible>
    for Application<'id, T, StationPermits<Types<'id, 's>, ModelCaps>>
{
    fn command(&mut self) -> Option<Command<'id, StationAsk<'id>>> {
        let command = match self.asks.front()? {
            Do::Connect => Command::Role(StationAsk::Connect(self.connect.take()?)),
            Do::Disconnect => Command::Role(StationAsk::Disconnect(self.disconnect.take()?)),
            Do::Scan => Command::Role(StationAsk::Scan(self.scan.take()?)),
            Do::ShutDown => Command::ShutDown(self.shutdown.take()?),
            other => panic!("{other:?} is no command"),
        };
        match self.asks.pop_front() {
            Some(Do::Connect) => self.wanted = true,
            Some(Do::Disconnect | Do::ShutDown) => self.wanted = false,
            _ => {}
        }
        Some(command)
    }
    fn refused(&mut self, refused: StationRefused<'id>) {
        let StationRefused { ask, why } = refused;
        match ask {
            StationAsk::Connect(permission) => {
                self.connect = Some(permission);
                self.wanted = why == StationRefusal::Linked;
            }
            StationAsk::Disconnect(permission) => self.disconnect = Some(permission),
            StationAsk::Scan(permission) => self.scan = Some(permission),
        }
        self.tells(Told::Refused(why));
    }
    fn told(&mut self, told: StationTold<'id>) {
        let told = match told {
            StationTold::Connected(permission, end) => {
                assert!(self.connect.replace(permission).is_none(), "it ends once");
                match end {
                    Connected::Linked(link) => {
                        assert_eq!(link.channel.number(), NETWORK_ON);
                        Told::Linked
                    }
                    Connected::GivenUp(why) => Told::GivenUp(why),
                    Connected::Replaced => Told::Replaced,
                }
            }
            StationTold::Disconnected(permission) => {
                assert!(
                    self.disconnect.replace(permission).is_none(),
                    "it ends once"
                );
                Told::Disconnected
            }
            StationTold::Scanned(permission, why) => {
                assert!(self.scan.replace(permission).is_none(), "it ends once");
                Told::Scanned {
                    whole: why.is_none(),
                }
            }
            StationTold::Linked(_) => Told::LinkedAgain,
            StationTold::Interrupted { again, .. } => Told::Interrupted {
                after: again.saturating_duration_since(self.now),
            },
            StationTold::Down { .. } => Told::Down,
        };
        self.tells(told);
    }
    // A frame may come late, to a station that has gone on.
    fn dropped(&mut self, _: StaRxError<Infallible>) {}
    fn compute(&mut self, _: Operation<'_, StationAsker>) {
        panic!("an open network asks for no curve");
    }
    fn completion(&mut self) -> Option<Completion<StationAsker>> {
        None
    }
    fn retired(&mut self, retired: Retired<'id, T, StationPermits<Types<'id, 's>, ModelCaps>>) {
        assert!(self.retired.replace(retired).is_none(), "it ends once");
        self.tells(Told::Retired);
    }
}

struct Same;

impl RandomSource for Same {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        octets.fill(3);
        Ok(())
    }
}

/// The most turns between two deadlines, and the most deadlines of one [`Do`]: a rest that does not come
/// is a failure.
const TURNS: usize = 200;
const DEADLINES: usize = 400;

/// Run `plan` from a stopped radio on, and say what it showed. Each lane is whole behind a shutdown.
fn shows(plan: &Plan<'_>) -> Shown {
    let mut radio_lane = Circulation::<RadioWord<PortOn>, RadioEndWord, RADIO_TICKETS>::new();
    let mut station_lane = Circulation::<
        StationWord<Block, ModelCaps>,
        EndWord<Block, ModelCaps>,
        STATION_COMMANDS,
    >::new();
    let mut unit_lane = UnitLane::<Vec<u8>, Measured, 1, UNITS>::new();
    let (radio_lane, station_lane, unit_lane) =
        (&mut radio_lane, &mut station_lane, &mut unit_lane);
    let test = pin!(branded::<Pools, _>(async |mint, _grant| {
        let shown = generation(async |for_radio| {
            generation(async |for_station| {
                generation(async |for_units| {
                    let radio = radio_lane.split(for_radio);
                    let station = station_lane.split(for_station);
                    let units = unit_lane.split(for_units);
                    let (authority, ()) = mint.into_pools();
                    let policy = ArbiterPolicy {
                        absence: ms(20),
                        quiet: Duration::ZERO,
                        lead: Duration::ZERO,
                        ..ArbiterPolicy::DEFAULT
                    };
                    let mut place = MaybeUninit::uninit();
                    let (arbiter, places) =
                        Arbiter::place(&mut place, policy.alone().unwrap(), authority);
                    let mut room = MaybeUninit::uninit();
                    let (machine, credits) = Station::build(
                        &mut room,
                        configuration(),
                        resources(places, station.tickets),
                        GroupCapacity::<2>::new(),
                    );
                    let roles = StationParts {
                        machine,
                        credits,
                        policy: StationPolicy {
                            retry: plan.policy,
                            behind_a_link: BEHIND_A_LINK,
                        },
                    };
                    let mut place = MaybeUninit::uninit();
                    let (mut controller, permissions) = Controller::<Alone<'_, '_, '_>, _>::place(
                        &mut place,
                        arbiter,
                        roles,
                        RadioTickets::of(radio.tickets),
                    );
                    let mut radio_up = radio::ControllerEnd {
                        commands: radio.send,
                        ends: radio.take,
                    };
                    let mut station_up = station::ControllerEnd {
                        commands: station.send,
                        ends: station.take,
                    };
                    let mut units_up = ControllerUnits {
                        units: units.receive,
                        read: units.raise,
                    };
                    let mut level = Level {
                        radio: radio::RadioEnd {
                            commands: radio.receive,
                            ends: radio.raise,
                        },
                        station: station::RadioEnd {
                            commands: station.receive,
                            ends: station.raise,
                        },
                        units: RadioUnits {
                            desk: UnitDesk::new::<16, 21>(
                                units.tickets,
                                Shares::constant::<4, 4, 4>(),
                            ),
                            units: units.send,
                            read: units.take,
                        },
                        on: None,
                        run: None,
                        released: false,
                        linked: false,
                        is: plan.network,
                        network: true,
                        admits: true,
                        starts_fail: 0,
                        runs: Vec::new(),
                        woke: false,
                        opened: 0,
                    };
                    let Permissions { roles, shutdown } = permissions;
                    let mut application = Application {
                        connect: Some(roles.connect),
                        disconnect: Some(roles.disconnect),
                        scan: Some(roles.scan),
                        shutdown: Some(shutdown),
                        asks: VecDeque::new(),
                        told: Vec::new(),
                        now: Instant::from_micros(1),
                        wanted: false,
                        retired: None,
                    };
                    let refused = controller.command(Command::Role(StationAsk::Connect(
                        application.connect.take().unwrap(),
                    )));
                    application.refused(refused.expect_err("no profile names a network"));
                    application.told.clear();
                    assert!(controller.set_profile(profile(true, plan.network)).is_ok());
                    let mut at = 0;
                    for step in plan.script {
                        let mut patience = ms(1_500);
                        match *step {
                            Do::Network(is) => level.network = is,
                            Do::Admits(is) => level.admits = is,
                            Do::Farewell => level.farewell(),
                            Do::Stops => assert!(level.acts(Act::Stops)),
                            Do::StartsFail(starts) => level.starts_fail = starts,
                            Do::Names(ours) => {
                                let taken = controller.set_profile(profile(ours, plan.network));
                                assert!(taken.is_ok(), "the station rests between two attempts");
                            }
                            Do::Waits(millis) => patience = ms(millis),
                            ask => application.asks.push_back(ask),
                        }
                        let end = application.now.saturating_add(patience);
                        for deadline in 0.. {
                            assert!(deadline < DEADLINES, "no rest: {:?}", application.told);
                            let mut until = None;
                            for turns in 0.. {
                                assert!(turns < TURNS, "turn after turn: {:?}", application.told);
                                let mut cut = Cut {
                                    lanes: StationLanes {
                                        radio: &mut radio_up,
                                        station: &mut station_up,
                                        units: &mut units_up,
                                    },
                                    level: &mut level,
                                    cuts: plan.cuts,
                                    at: &mut at,
                                };
                                let now = application.now;
                                let asks = application.asks.len();
                                let turned = turn(
                                    &mut controller,
                                    &mut cut,
                                    &mut application,
                                    &mut Beside {
                                        aes: &mut SoftwareAes128,
                                        random: &mut Same,
                                        events: &mut (),
                                        now,
                                    },
                                );
                                assert!(
                                    application.asks.len() == asks || turned.again.is_raised(),
                                    "another command may lie behind the one that was taken"
                                );
                                until = turned.until;
                                let mut acted = core::mem::take(&mut level.woke);
                                while level.takes_radio() || level.takes_station() {
                                    acted = true;
                                    if plan.pace == Pace::One {
                                        break;
                                    }
                                }
                                if !acted
                                    && !turned.radio.is_raised()
                                    && !turned.again.is_raised()
                                    && application.asks.is_empty()
                                {
                                    break;
                                }
                            }
                            match until {
                                Some(until) if until < end => {
                                    application.now = until.max(application.now);
                                }
                                Some(_) | None => break,
                            }
                        }
                        if matches!(step, Do::Waits(_)) {
                            application.now = end;
                        }
                    }
                    let shown = Shown {
                        told: application.told,
                        runs: level.runs,
                        cuts: at,
                        linked: level.linked,
                        on: level.on.is_some(),
                        wanted: application.wanted,
                        opened: level.opened,
                    };
                    if let Some(retired) = application.retired {
                        level.units.take_read();
                        assert!(level.units.desk.is_whole(), "each frame went home");
                        let _whole = Circulation::reunite(
                            Ends {
                                send: radio_up.commands,
                                receive: level.radio.commands,
                                take: radio_up.ends,
                            },
                            retired.radio.into_lane(),
                        );
                        let _whole = Circulation::reunite(
                            Ends {
                                send: station_up.commands,
                                receive: level.station.commands,
                                take: station_up.ends,
                            },
                            retired.roles.tickets.into_lane(),
                        );
                    }
                    shown
                })
                .await
            })
            .await
        })
        .await;
        (((), ()), shown)
    }));
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(shown) = Future::poll(test, &mut cx) else {
        panic!("the test waits for nothing");
    };
    shown
}

static CAPABILITIES: AssociationCapabilities = AssociationCapabilities {
    ht: HtCapabilityElements {
        mhz20: [0; 28],
        mhz40: [0; 28],
    },
    ht_with_he: [0; 28],
    he: [0; 24],
    he_extended: None,
    wmm: [0; 9],
};

fn configuration() -> StaConfig<On> {
    let channels = [1, NETWORK_ON].map(channel);
    let channels =
        StationChannel::all(&oer_protocols_radio_regulatory::TEST_DOMAIN, channels).unwrap();
    let channels = channels.map(|channel| ScanChannel {
        channel,
        he_power: StaHePower {
            power_capability: StaPowerCapability::new(Dbm::new(-11), Dbm::new(20)).unwrap(),
            ul_mu_power: HeUlMuPowerCapability::from_rate_power_indices([10; 10]).unwrap(),
        },
    });
    StaConfig {
        address: OwnAddress::new(IndividualAddress::new(Eui48::new(OWN)).unwrap()),
        channels: ScanChannels::new(Vec::from(channels).leak()).unwrap(),
        wide_channels: &[],
        dwell: ms(10),
        scan_ends: ScanEnds::BehindTheLast,
        skipped_absences: 3,
        access_point_margin: Decibels::new(6),
        supported_rates: Set::of_each([SupportedRate::Dsss1M, SupportedRate::Dsss2M]),
        basic_rates: Set::of_each([SupportedRate::Dsss1M]),
        association: &CAPABILITIES,
        listen_interval: StationListenInterval::new(10).unwrap(),
        tx_block_ack: None,
        policy: POLICY,
    }
}

fn resources<'id, 's>(
    places: StationPlaces<'id, Child<Installation<'id>, 0>>,
    tickets: [station::StationTicket<'s>; STATION_COMMANDS],
) -> StationResources<'id, Types<'id, 's>, On> {
    StationResources {
        places,
        permits: StationPermits {
            tickets: StationTickets::of(tickets),
            block: Block(std::vec![0; STA_FRAME_CAPACITY]),
            link: leaked(),
            pairwise: leaked(),
            group: leaked(),
        },
    }
}

fn profile(ours: bool, network: Network) -> StaProfile<ModelCaps> {
    let ssid = if ours { SSID } else { b"elsewhere" };
    StaProfile {
        ssid: heapless::Vec::from_slice(ssid).unwrap(),
        security: match network {
            Network::Open => StaSecurity::Open,
            Network::Wpa2 => StaSecurity::Wpa2Personal {
                pmk: Pmk::from_bytes(PMK),
            },
        },
        phy: StaPhyRequest::new(PhyFormat::NonHt.set(), Width::Mhz20).unwrap(),
    }
}

/// What `script` shows by `policy`, the level doing all of its work behind each turn.
fn runs(policy: &'static RetryPolicy, script: &[Do]) -> Shown {
    shows(&Plan {
        script,
        policy,
        cuts: &[],
        pace: Pace::Whole,
        network: Network::Open,
    })
}

/// The first attempt that comes to a link ends the Connect, and a shutdown ends everything: the link,
/// the run and the installation, each once.
#[test]
fn a_connect_ends_with_its_link_and_a_shutdown_with_the_installation() {
    let shown = runs(&TWICE, &[Do::Connect]);
    assert_eq!(shown.told, [Told::Linked]);
    assert!(shown.linked && shown.on);
    let shown = runs(&TWICE, &[Do::Connect, Do::ShutDown]);
    assert_eq!(shown.told, [Told::Linked, Told::Retired]);
    assert!(!shown.linked && !shown.on);
    // One that never ran is released too, and takes no command any more.
    let shown = runs(&TWICE, &[Do::ShutDown, Do::Connect]);
    let refused = Told::Refused(StationRefusal::ShutsDown);
    assert_eq!(shown.told, [Told::Retired, refused]);
}

/// A network that is not there is given up behind the policy's attempts, with the last one's cause, and
/// the radio stops then: nobody needs it.
#[test]
fn a_connect_is_given_up_behind_the_policys_attempts() {
    let shown = runs(&TWICE, &[Do::Network(false), Do::Connect]);
    let [Told::GivenUp(StationFailure::Station(StaDisconnectReason::NotFound { .. }))] =
        shown.told[..]
    else {
        panic!("{:?}", shown.told);
    };
    assert!(!shown.on);
    // The next one has every attempt again.
    let script = [
        Do::Network(false),
        Do::Connect,
        Do::Network(true),
        Do::Connect,
    ];
    assert_eq!(runs(&TWICE, &script).told[1..], [Told::Linked]);
}

/// Without a last attempt a station finds its network again however long that was gone.
#[test]
fn an_endless_policy_comes_back_to_a_network_that_was_long_gone() {
    let script = [
        Do::Network(false),
        Do::Connect,
        Do::Waits(20_000),
        Do::Network(true),
        Do::Waits(1_000),
    ];
    let shown = runs(&ENDLESS, &script);
    assert_eq!(shown.told, [Told::Linked]);
}

/// A link that its access point ended comes back by the policy, behind that link's own pause, with no
/// command of the application's; one that is not found again is down behind the attempts.
#[test]
fn a_lost_link_comes_back_by_the_policy() {
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    let shown = runs(&TWICE, &[Do::Connect, Do::Farewell]);
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::LinkedAgain]);
    let script = [Do::Connect, Do::Network(false), Do::Farewell];
    let shown = runs(&TWICE, &script);
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::Down]);
    assert!(!shown.on);
}

/// A run that ended by itself is one failure of its station's: the radio runs again, on the channel of
/// the last link, and the station is linked again to the same network.
#[test]
fn a_run_that_ended_by_itself_is_one_failure() {
    let shown = runs(&TWICE, &[Do::Connect, Do::Stops]);
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    assert_eq!(shown.told, [Told::Linked, interrupted, Told::LinkedAgain]);
    assert_eq!(shown.runs, [1, NETWORK_ON]);
}

/// What comes of a failure in its pause is no second one: a run that ends by itself then takes no attempt
/// from a station that waits for its next.
#[test]
fn a_run_that_ends_in_a_pause_spends_nothing() {
    let script = [
        Do::Network(false),
        Do::Connect,
        Do::Stops,
        Do::Network(true),
        Do::Waits(11_000),
    ];
    assert_eq!(runs(&SLOWLY, &script).told, [Told::Linked]);
}

/// A start that fails spends an attempt too.
#[test]
fn a_start_that_fails_spends_an_attempt() {
    let shown = runs(&TWICE, &[Do::StartsFail(1), Do::Connect]);
    assert_eq!(shown.told, [Told::Linked]);
    let shown = runs(&TWICE, &[Do::StartsFail(2), Do::Connect]);
    let [Told::GivenUp(StationFailure::Radio(NotStarted::Unreached(_)))] = shown.told[..] else {
        panic!("{:?}", shown.told);
    };
    assert_eq!(shown.runs.len(), 2);
}

/// A disconnect ends the attempts, in a pause between two of them as well as under one, and the link
/// that it finds. The Connect that it took the place of ends as replaced.
#[test]
fn a_disconnect_ends_the_attempts_and_the_link() {
    let shown = runs(&ENDLESS, &[Do::Connect, Do::Disconnect]);
    assert_eq!(shown.told, [Told::Linked, Told::Disconnected]);
    assert!(!shown.on, "nobody needs the radio");
    for waits in [0, 5, 60, 130, 300] {
        let script = [
            Do::Network(false),
            Do::Connect,
            Do::Waits(waits),
            Do::Disconnect,
            Do::Waits(5_000),
        ];
        let shown = runs(&ENDLESS, &script);
        assert_eq!(shown.told, [Told::Replaced, Told::Disconnected], "{waits}");
        assert!(!shown.on);
    }
    // With nothing to end it ends at once.
    let shown = runs(&ENDLESS, &[Do::Disconnect]);
    assert_eq!(shown.told, [Told::Disconnected]);
    assert!(shown.runs.is_empty());
}

/// The application's Connect has the policy's attempts whatever the policy was at: it counts from one
/// again, and a link that the application asked to go is no failure.
#[test]
fn a_connect_begins_the_attempts_anew() {
    let script = [
        Do::Connect,
        Do::Disconnect,
        Do::Connect,
        Do::Network(false),
        Do::Farewell,
    ];
    let told = runs(&TWICE, &script).told;
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    assert_eq!(
        told,
        [
            Told::Linked,
            Told::Disconnected,
            Told::Linked,
            interrupted,
            Told::Down
        ]
    );
    // A linked one is not connected again.
    let refused = Told::Refused(StationRefusal::Linked);
    let shown = runs(&TWICE, &[Do::Connect, Do::Connect]);
    assert_eq!(shown.told, [Told::Linked, refused]);
}

/// The attempts go on with the network that was named last, in a pause between two of them too, and a run
/// that ended keeps it.
#[test]
fn the_attempts_are_for_the_network_named_last() {
    let script = [
        Do::Names(false),
        Do::Connect,
        Do::Names(true),
        Do::Waits(1_000),
        Do::Stops,
    ];
    let interrupted = Told::Interrupted {
        after: BEHIND_A_LINK,
    };
    let told = runs(&ENDLESS, &script).told;
    assert_eq!(told, [Told::Linked, interrupted, Told::LinkedAgain]);
}

/// A scan is of a linked station, and the link stays.
#[test]
fn a_scan_is_beside_a_link() {
    let refused = Told::Refused(StationRefusal::NotLinked);
    assert_eq!(runs(&TWICE, &[Do::Scan]).told, [refused]);
    let shown = runs(&TWICE, &[Do::Connect, Do::Scan]);
    assert_eq!(shown.told, [Told::Linked, Told::Scanned { whole: true }]);
    assert!(shown.linked);
}

/// An access point that refuses a station is one failure an attempt, and one that takes it again ends
/// them.
#[test]
fn a_refused_join_is_tried_again() {
    let script = [Do::Admits(false), Do::Connect];
    let shown = runs(&TWICE, &script);
    let failed = StationFailure::Station(StaDisconnectReason::AuthenticationFailed);
    assert_eq!(shown.told, [Told::GivenUp(failed)]);
    let script = [
        Do::Admits(false),
        Do::Connect,
        Do::Waits(3_000),
        Do::Admits(true),
        Do::Waits(3_000),
    ];
    assert_eq!(runs(&ENDLESS, &script).told, [Told::Linked]);
}

/// What the searches begin from. In each the network is there at last.
const SCRIPTS: [&[Do]; 7] = [
    &[Do::Connect],
    &[Do::Connect, Do::Farewell],
    &[Do::Connect, Do::Disconnect],
    &[Do::Connect, Do::ShutDown],
    &[Do::Connect, Do::Farewell, Do::Disconnect, Do::Connect],
    &[Do::Connect, Do::Scan, Do::ShutDown],
    &[
        Do::Network(false),
        Do::Connect,
        Do::Network(true),
        Do::ShutDown,
    ],
];

/// What holds of every order: the controller and the level agree at rest, each command ended once (the
/// application's own checks), what the application wants is so, and no failure spent two attempts. The
/// level's checks hold a run, a halt and a release to their conditions.
fn holds(script: &[Do], (network, pace): (Network, Pace), cuts: &[(usize, Act)]) -> usize {
    let gone = script.contains(&Do::Network(false));
    let shown = shows(&Plan {
        script,
        policy: if gone { &ENDLESS } else { &ENOUGH },
        cuts,
        pace,
        network,
    });
    let retired = shown.told.contains(&Told::Retired);
    let is = (retired, shown.linked, shown.on);
    let shuts = script.contains(&Do::ShutDown);
    assert_eq!(
        is,
        (shuts, shown.wanted, shown.wanted),
        "{script:?} {pace:?} {cuts:?} {:?}",
        shown.told
    );
    // A link that was opened stood, though its run was over by the time that this was read. One that a
    // Disconnect found is told to nobody.
    if network == Network::Wpa2 && !shuts && !script.contains(&Do::Disconnect) {
        let links = |told: &&Told| matches!(told, Told::Linked | Told::LinkedAgain);
        let told = shown.told.iter().filter(links).count();
        assert_eq!(
            told, shown.opened,
            "{script:?} {pace:?} {cuts:?} {:?}",
            shown.told
        );
    }
    // The last that it heard of a link that it wants is that it stands.
    let stands = |told: &Told| match told {
        Told::Linked | Told::LinkedAgain => Some(true),
        Told::Interrupted { .. } | Told::Disconnected | Told::Replaced => Some(false),
        _ => None,
    };
    if shown.wanted {
        let last = shown.told.iter().rev().find_map(stands);
        assert_eq!(
            last,
            Some(true),
            "{script:?} {network:?} {cuts:?} {:?}",
            shown.told
        );
    }
    let given_up = |told: &Told| matches!(told, Told::GivenUp(_) | Told::Down);
    assert!(!shown.told.iter().any(given_up), "{script:?} {cuts:?}");
    shown.cuts
}

/// The orders of `script` in which the level does two things at the most between two reads of any turn,
/// `every` being how far apart the second ones lie that are looked at.
fn search(script: &[Do], over: (Network, Pace), every: usize) -> usize {
    const ACTS: [Act; 3] = [Act::Radio, Act::Station, Act::Stops];
    let mut orders = 1;
    for first in 0..holds(script, over, &[]) {
        for act in ACTS {
            let cuts = holds(script, over, &[(first, act)]);
            orders += 1;
            for second in (first..cuts).step_by(every) {
                for then in ACTS {
                    let _: usize = holds(script, over, &[(first, act), (second, then)]);
                    orders += 1;
                }
            }
        }
    }
    orders
}

/// A level that does all of its work behind a turn, and one that is always late.
const PACES: [Pace; 2] = [Pace::Whole, Pace::One];

/// The level comes between any two reads: every place once, and two of them a way apart. A run's end is read
/// with what a role achieved in it and without, before the end of what was asked and behind it.
fn searches(network: Network, scripts: &[&[Do]]) {
    for script in scripts {
        for pace in PACES {
            assert!(search(script, (network, pace), 397) > 300);
        }
    }
}

/// The link of an open network stands by a frame.
#[test]
fn every_order_over_an_open_network_comes_to_rest() {
    searches(Network::Open, &SCRIPTS);
}

/// That of a protected one stands by an end of the station's lane.
#[test]
fn every_order_over_a_protected_network_comes_to_rest() {
    let (some, _) = SCRIPTS.split_at(4);
    searches(Network::Wpa2, some);
}

#[test]
fn every_order_of_the_others_over_a_protected_network_comes_to_rest() {
    let (_, others) = SCRIPTS.split_at(4);
    searches(Network::Wpa2, others);
}

/// The same with every second place.
#[test]
#[ignore = "the full run"]
fn every_order_of_two_cuts_comes_to_rest_full() {
    for script in SCRIPTS {
        for network in [Network::Open, Network::Wpa2] {
            for pace in PACES {
                let orders = search(script, (network, pace), 1);
                std::println!("{orders} orders of {script:?}, {network:?}, {pace:?}");
            }
        }
    }
}
