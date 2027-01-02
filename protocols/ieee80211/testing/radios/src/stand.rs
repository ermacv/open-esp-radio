//! The controller over the real lanes, driven by a script of the application's, with a level at their other
//! end that a test chooses ([`Radio`]).

use oer_protocols_ieee80211_testing_model::engines::software;
use std::boxed::Box;
use std::collections::VecDeque;
use std::vec::Vec;

use core::convert::Infallible;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_memory_hand_over::{Circulation, Ends, Scope, generation};
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Set;
use oer_portable_values_power::{Dbm, Decibels};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::Signal;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterPool, Channel, ChannelWidth, FrameRoom, InstanceChannel, PhyFormat, RegulatedChannel,
    StationChannel, SupportedChannel, Width,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicy, StationPlaces};
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointFailure, AccessPointRefusal,
};
use oer_protocols_ieee80211_core_controller::failing::{RadioPolicy, RadioPolicyValues};
use oer_protocols_ieee80211_core_controller::permission::{Permission, kind};
use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy, RetryPolicyValues};
use oer_protocols_ieee80211_core_controller::station::{
    Connected, StationAlone, StationAsk, StationAsked, StationFailure, StationParts, StationPolicy,
    StationRefusal, StationRefused, StationTold,
};
use oer_protocols_ieee80211_core_controller::{Command, Controller, Permissions, Retired, Roles};
use oer_protocols_ieee80211_core_datapath::engine::{
    EndWord, LinkFacts, STATION_COMMANDS, StationCommand, StationEnd, StationTickets, StationWord,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_installation::keeper::{RadioCommand, RadioEnded, RadioTickets};
use oer_protocols_ieee80211_core_roles_sta::association::{StaHePower, StaPhyRequest};
use oer_protocols_ieee80211_core_roles_sta::join::association::StaAssociationPolicy;
use oer_protocols_ieee80211_core_roles_sta::join::sae::StaSaePolicy;
use oer_protocols_ieee80211_core_roles_sta::link_monitor::StaLinkPolicy;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    AirStands, BeaconsStand, GroupCapacity, ScanChannel, ScanChannels, ScanEnds, StaConfig,
    StaProfile, StaRxError, StaSecurity, StaTypes, Station, StationPermits, StationResources,
};
use oer_protocols_ieee80211_core_roles_sta::policy::{StaPolicy, UnmetHe};
pub use oer_protocols_ieee80211_core_roles_sta::request::PowerSave;
use oer_protocols_ieee80211_core_roles_sta::request::StationListenInterval;
use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    Idleness, TxBlockAckPolicy, TxBlockAckPolicyValues, TxBlockAckRetry,
};
use oer_protocols_ieee80211_runtime::controller::{
    Above, Beside, Lanes, StationLanes, UnitLane as Lies, turn,
};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::{radio, station};
use oer_protocols_ieee80211_testing_model::{InterfaceState, MODEL_PLACES, ModelCaps, ModelMeta};
use oer_protocols_ieee80211_wire::address::OwnAddress;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::rates::SupportedRate;
use oer_protocols_ieee80211_wire::security::LinkSecurity;
use oer_protocols_ieee80211_wire::station::{
    AssociationCapabilities, HeUlMuPowerCapability, StaPowerCapability,
};
use oer_protocols_radio_contracts_installation::{Child, LocalId, Root, branded};

use crate::curve::{Curve, Owner, Right};
use crate::engine::ByEngine;
use crate::ether::End;
use crate::network::{Air, NETWORK_ON, Network, OWN, PMK, SSID, client, credential};
use crate::rules::{Asks, Clients, EndOf, Rules, Seen};
use crate::scripted::ByScript;

pub const UNITS: usize = 4;
/// The receive window of a peer: with every unit out the ring keeps a place.
pub const WINDOW: usize = MODEL_PLACES - UNITS - 1;

pub type Pools = (ArbiterPool, ());
pub type Installation<'id> = Root<LocalId<'id>>;
type On = StationChannel<ModelCaps>;
pub type PortOn = SupportedChannel<ModelCaps>;

type Brand<'b> = core::marker::PhantomData<fn(&'b ()) -> &'b ()>;

pub struct Types<'id, 's, B>(Brand<'id>, Brand<'s>, core::marker::PhantomData<fn() -> B>);

impl<'id, 's, B: FrameRoom> StaTypes for Types<'id, 's, B> {
    type ArbiterPath = Child<Installation<'id>, 0>;
    type ConfigurationPath = Child<Installation<'id>, 1>;
    type Ticket = station::StationTicket<Scope<'s>>;
    type Block = B;
    type RxMeta = ModelMeta;
    type Curve = Right<StationAsker>;
}

type Alone<'r, 'id, 's, B> = StationAlone<'r, 'id, Types<'id, 's, B>, On>;

pub const fn ms(millis: u32) -> Duration {
    Duration::from_millis(millis)
}

pub fn leaked<T>() -> &'static mut MaybeUninit<T> {
    Box::leak(Box::new(MaybeUninit::uninit()))
}

pub fn channel(number: u8) -> Channel {
    Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap()
}

/// The channel of 2.4 GHz with this number, as the port is tuned to it.
pub fn port_on(number: u8) -> PortOn {
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel(number)))
        .unwrap();
    SupportedChannel::new(permitted).unwrap()
}

/// Of a link that no silence ends: the test says when it is lost.
pub const FOREVER: NonZeroDuration = NonZeroDuration::constant::<{ u64::MAX }>();

const fn policy(silence: NonZeroDuration) -> StaPolicy {
    StaPolicy {
        authentication: NonZeroDuration::constant::<500_000>(),
        authentications: NonZeroU8::MIN,
        association: StaAssociationPolicy {
            answer: NonZeroDuration::constant::<500_000>(),
            requests: NonZeroU8::new(3).unwrap(),
            comeback: oer_protocols_ieee80211_wire::tsf::ComebackTime::new(5_000),
            comeback_margin: oer_protocols_ieee80211_wire::tsf::ComebackTime::new(100),
        },
        sae: StaSaePolicy {
            commit: NonZeroDuration::constant::<4_000_000>(),
            confirm: NonZeroDuration::constant::<2_000_000>(),
        },
        message1: NonZeroDuration::constant::<3_000_000>(),
        message3: NonZeroDuration::constant::<6_000_000>(),
        sa_query: SaQueryNumbers {
            retry: NonZeroDuration::constant::<200_000>(),
            timeout: NonZeroDuration::constant::<1_024_000>(),
        },
        frame: NonZeroDuration::constant::<5_000_000>(),
        link: StaLinkPolicy {
            silence,
            answered: NonZeroDuration::constant::<3_000_000>(),
            probe: NonZeroDuration::constant::<500_000>(),
            probes: NonZeroU8::MIN,
            directed: 1,
        },
        unmet_he: UnmetHe::Disregarded,
    }
}

pub const fn retry(attempts: Attempts) -> RetryPolicy {
    match RetryPolicy::new(RetryPolicyValues {
        attempts,
        first: NonZeroDuration::constant::<100_000>(),
        longest: Duration::from_millis(400),
    }) {
        Ok(policy) => policy,
        Err(_) => panic!("the values are a policy"),
    }
}

/// Of a radio whose failures are the roles' alone: more in a row than any test makes, without a pause.
pub static STEADY: RadioPolicy = failing(NonZeroU8::MAX, Duration::ZERO, NonZeroU8::MAX);

/// Of a radio that is off behind `most` failures in a row, `pause` apart, and is taken down from the one numbered
/// `down_from` on. A run of a second ends the row.
pub const fn failing(most: NonZeroU8, pause: Duration, down_from: NonZeroU8) -> RadioPolicy {
    match RadioPolicy::new(RadioPolicyValues {
        most,
        pause,
        down_from,
        quiet: NonZeroDuration::constant::<1_000_000>(),
    }) {
        Ok(policy) => policy,
        Err(_) => panic!("the values are a policy"),
    }
}

/// The pause behind a link that stood.
pub const BEHIND_A_LINK: Duration = Duration::from_millis(30);

/// What a test has happen, each once the last came to rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Do {
    Connect,
    Disconnect,
    Scan,
    ShutDown,
    /// Our own network is to run, or not to.
    Start,
    Stop,
    /// The station and our own network at once.
    Both,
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
    /// Each of these clients of our own network asks to be authenticated, all at once.
    Authenticate(&'static [u8]),
    /// The same, to be associated.
    Associate(&'static [u8]),
    /// Each of the first sends data, and then the last one says that it leaves.
    Data(&'static [u8], Option<u8>),
    /// Nothing but this time.
    Waits(u32),
    /// The owner of the curve's engine answers the operation that waits for it, or goes ([`Owner`]).
    Answers,
}

/// How many keys an interface of the port holds.
pub(crate) fn keys_of(state: &InterfaceState) -> usize {
    state.pairwise.iter().flatten().count() + state.groups.iter().flatten().count()
}

/// What the level does between two reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Act {
    /// It takes the next command of the radio's lane.
    Radio,
    /// The next one of the station's.
    Station,
    /// The port needs a stop.
    Stops,
    /// The next move of the radio fails, and the run with it.
    MoveFails,
    /// The next one does not begin. The engine's level refuses none.
    MoveStays,
}

/// What a run showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told {
    Linked,
    GivenUp(StationFailure),
    Replaced,
    Disconnected,
    Scanned {
        whole: bool,
    },
    LinkedAgain,
    /// The network's transition to WPA3 is over.
    TransitionOver,
    TransitionUnsaid,
    /// How the station reads the beacons of its link from now on.
    Beacons(BeaconsStand),
    /// How the link's network has its channel from now on.
    Air(AirStands),
    Interrupted {
        after: Duration,
    },
    Down,
    Refused(StationRefusal),
    Retired,
    /// Not the application, but the owner of what is under the port: it was to take that down.
    TakesDown,
    /// Of our own network.
    Own(Own),
}

/// What the application was told of its own network, with its channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Own {
    Serves(u8),
    GivenUp(AccessPointFailure),
    Replaced,
    Stopped,
    ServesAgain(u8),
    Interrupted {
        after: Duration,
    },
    GivesWay,
    Down,
    /// A client, by the last octet of its address.
    Joined(u8),
    Left(u8),
    Refused(AccessPointRefusal),
}

pub struct Plan<'p> {
    pub by: By,
    pub script: &'p [Do],
    pub policy: &'static RetryPolicy,
    pub radio: &'static RadioPolicy,
    /// What the level does at the cuts of these numbers, beside all that it does behind each turn.
    pub cuts: &'p [(usize, Act)],
    pub pace: Pace,
    pub network: Network,
    /// How far behind its Association Response the network's first Message 1 lies.
    pub spacing: Duration,
    /// How long the application's level is about something else before each turn.
    pub late: Duration,
    /// The air of a meeting with another radio of ours, in place of the test's network.
    pub ether: Option<End>,
    /// For how long the station's network may be silent before the station asks whether it is there.
    pub silence: NonZeroDuration,
    /// How many bursts of data the role's network has behind its link ([`Talks`](crate::engine::Talks)). A station
    /// with any is one of HT with QoS, and makes agreements.
    pub talks: u8,
    /// Whether the radio of the station sleeps while it is connected: of an access point its clients'.
    pub power_save: PowerSave,
}

/// Whose the data's level is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum By {
    /// The test's own.
    Script,
    /// The data engine's, over the model of a port.
    Engine,
}

/// What the level does behind a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pace {
    /// All that it was asked.
    Whole,
    /// One thing: every other end is late.
    One,
}

#[derive(Debug, Default)]
pub struct Shown {
    pub told: Vec<Told>,
    /// Why each attempt failed behind which another was made.
    pub failed: Vec<StationFailure>,
    /// How long after the beginning each was told.
    pub at: Vec<Duration>,
    /// How each link is protected that the application was told of, the station's or a client's.
    pub links: Vec<LinkSecurity>,
    /// The runs that the radio was asked for, by their channel.
    pub runs: Vec<u8>,
    /// What the rules of the models were held to.
    pub seen: Seen,
    pub cuts: usize,
    pub linked: bool,
    pub on: bool,
    /// Whether the application wants a link still, by what it asked and was told.
    pub wanted: bool,
    /// How many handshakes were over with a delivered Message 4, of a level that counts them.
    pub opened: Option<usize>,
    /// The access point's network is on the air.
    pub serves: bool,
    /// How many chains of more than one frame went.
    pub aggregates: usize,
    /// How many keys the port holds.
    pub keys: usize,
    /// How many Messages 1 the network said.
    pub said: u8,
    /// The management frames of our own network but for its beacons, by their first octet and the last one of
    /// whom each is for.
    pub sent: Vec<(u8, u8)>,
    /// How many words of strangers found no ticket.
    pub unheard: u16,
}

/// What a level says that did something, or did not.
pub(crate) const fn did(acted: bool) -> Signal {
    if acted { Signal::Raised } else { Signal::Quiet }
}

/// The data's level, as the test drives it.
pub trait Level {
    /// It does `act` between two reads of a turn.
    fn acts(&mut self, act: Act);
    /// It does what it has to, behind a turn: raised when it did something.
    fn serves(&mut self, pace: Pace) -> Signal;
    /// When it wants its turn though nobody asks.
    fn until(&mut self) -> Option<Instant>;
    fn is_now(&mut self, now: Instant);
    /// The next start of the radio fails.
    fn fails_the_next_start(&mut self);
    fn air(&mut self) -> &mut Air;
    /// The access point sends the station away.
    fn farewell(&mut self);
    /// `frame` came over the air that another radio of ours is on.
    fn hears(&mut self, _on: Channel, _frame: &[u8]) {
        panic!("this level has the test's network");
    }
    /// `frames` of our own network's clients come at once.
    fn clients_say(&mut self, _frames: &[Vec<u8>]) {
        panic!("no network of ours is there");
    }
    fn stands(&mut self) -> Stands;
}

/// What is so at a level.
pub struct Stands {
    pub on: bool,
    pub linked: bool,
    /// Our own network is on the air.
    pub serves: bool,
    pub opened: Option<usize>,
}

/// The radio's ends of the three lanes.
pub struct RadioSide<'p, 'r, 's, 'u, B, U> {
    pub radio: radio::RadioEnd<'p, Scope<'r>, PortOn>,
    pub station: station::RadioEnd<'p, Scope<'s>, B, ModelCaps>,
    pub units: RadioUnits<'p, Scope<'u>, U, ModelMeta, 1, UNITS>,
}

/// What makes a level at the lanes' other end.
pub trait Radio {
    /// The room of the station's frames.
    type Block: FrameRoom;
    /// A received frame, lent.
    type Unit: AsRef<[u8]>;

    /// Lend `body` the level of `side` in `air`, with the station's block: the side comes back.
    fn stands<'p, 'r, 's, 'u, R>(
        self,
        side: RadioSide<'p, 'r, 's, 'u, Self::Block, Self::Unit>,
        air: Air,
        body: impl FnOnce(&mut dyn Level, Self::Block) -> R,
    ) -> (R, RadioSide<'p, 'r, 's, 'u, Self::Block, Self::Unit>);
}

/// The lanes of a turn, which the level cuts between any two uses.
struct Cut<'x, L, W> {
    lanes: &'x mut L,
    level: &'x mut dyn Level,
    cuts: &'x [(usize, Act)],
    at: &'x mut usize,
    starts: &'x mut Starts,
    rules: &'x mut Rules,
    /// Who reads a role's command for the rules.
    reads: PhantomData<W>,
}

/// The starts that the radio was asked for.
#[derive(Default)]
struct Starts {
    /// The next so many fail.
    fail: u8,
    /// Each by its channel.
    asked: Vec<u8>,
}

impl<L, W> Cut<'_, L, W> {
    fn cut(&mut self) {
        let at = *self.at;
        *self.at += 1;
        for (_, act) in self.cuts.iter().filter(|(cut, _)| *cut == at) {
            self.level.acts(*act);
        }
    }
}

impl<'id, R, T, L, W> Lanes<'id, R, T> for Cut<'_, L, W>
where
    R: Roles<'id>,
    L: Lanes<'id, R, T>,
    W: Scripted<'id, R, T>,
{
    const UNITS: usize = L::UNITS;

    fn radio_ended(&mut self) -> Option<RadioEnded<T>> {
        self.cut();
        let ended = self.lanes.radio_ended()?;
        self.rules.radio_ended(&ended);
        Some(ended)
    }
    fn role_ended(&mut self) -> Option<R::Ended> {
        self.cut();
        let ended = self.lanes.role_ended()?;
        self.rules.role_ended(W::ends(&ended));
        Some(ended)
    }
    fn unit(&mut self, read: impl FnOnce(R::Unit<'_>)) -> Lies {
        self.cut();
        self.lanes.unit(read)
    }
    fn ask_radio(
        &mut self,
        command: RadioCommand<T, oer_protocols_ieee80211_core_controller::PortChannel<R::Channel>>,
    ) {
        if let RadioCommand::Run { on, .. } = &command {
            self.starts.asked.push(on.channel().number());
            if let Some(left) = self.starts.fail.checked_sub(1) {
                self.starts.fail = left;
                self.level.fails_the_next_start();
            }
        }
        self.rules.asks_radio(&command);
        self.lanes.ask_radio(command);
        self.cut();
    }
    fn order(&mut self, order: R::Order) {
        self.rules.orders(W::asks(&order));
        self.lanes.order(order);
        self.cut();
    }
}

/// The right to have all under the port taken down.
#[derive(Debug)]
pub struct ToTakeDown;

/// What a script has of an application: what it asks next, and what it was told and when.
pub(crate) struct Log {
    pub asks: VecDeque<Do>,
    pub told: Vec<Told>,
    /// Why each attempt failed behind which another was made.
    pub failed: Vec<StationFailure>,
    pub at: Vec<Duration>,
    pub links: Vec<LinkSecurity>,
    pub now: Instant,
    /// The curve engine has an answer, which nobody will tell of again.
    pub computed: bool,
    /// The curve engines' answers were asked for last with one there: another may lie behind it, which wakes nobody.
    pub unread: bool,
    /// The script says that the engine's owner goes on.
    pub answers: bool,
    /// What is under the port is down, which nobody will tell of again.
    pub down: Option<ToTakeDown>,
}

impl Log {
    pub fn new() -> Self {
        Self {
            asks: VecDeque::new(),
            told: Vec::new(),
            failed: Vec::new(),
            at: Vec::new(),
            links: Vec::new(),
            now: BEGINS,
            computed: false,
            unread: false,
            answers: false,
            down: None,
        }
    }

    pub fn take_down(&mut self, right: ToTakeDown) {
        self.tells(Told::TakesDown);
        assert!(self.down.replace(right).is_none(), "it is asked once");
    }

    pub fn tells(&mut self, told: Told) {
        self.told.push(told);
        self.at.push(self.now.saturating_duration_since(BEGINS));
    }
}

/// An application that a script drives.
pub(crate) trait Scripted<'id, R: Roles<'id>, T> {
    /// Those of the roles' lanes.
    const TICKETS: usize;

    fn log(&mut self) -> &mut Log;
    /// The station's next Connect is to this network.
    fn names(&mut self, network: StaProfile<ModelCaps>);
    /// What the rules look at of a role's command, and of its end.
    fn asks(order: &R::Order) -> Asks;
    fn ends(ended: &R::Ended) -> EndOf;
}

impl<'r, 'id, 's, T, P, B: FrameRoom> Scripted<'id, Alone<'r, 'id, 's, B>, T>
    for Application<'id, T, P>
{
    const TICKETS: usize = STATION_COMMANDS;

    fn log(&mut self) -> &mut Log {
        &mut self.log
    }
    fn names(&mut self, network: StaProfile<ModelCaps>) {
        self.joins = network;
    }
    fn asks(order: &<Alone<'r, 'id, 's, B> as Roles<'id>>::Order) -> Asks {
        station_asks(order)
    }
    fn ends(ended: &<Alone<'r, 'id, 's, B> as Roles<'id>>::Ended) -> EndOf {
        station_ends(ended)
    }
}

/// What the rules look at of a station's command.
pub fn station_asks<T, B, K>(order: &StationCommand<T, B, K>) -> Asks {
    match order {
        StationCommand::Link(_, facts) if matches!(**facts, LinkFacts::Made(_)) => Asks::Links,
        StationCommand::Unlink(_) | StationCommand::Stop(_) => Asks::Unlinks,
        StationCommand::Is(_, is, _) => Asks::Is(*is),
        StationCommand::Watch(..) => Asks::Watches,
        StationCommand::Idles(..) => Asks::Idles,
        _ => Asks::Another,
    }
}

/// The same of its end.
pub fn station_ends<T, B, K>(ended: &StationEnd<T, B, K>) -> EndOf {
    match ended {
        StationEnd::Is(_, end) => EndOf::Is(*end),
        StationEnd::Watched(..) => EndOf::Watched,
        StationEnd::Idle(_) => EndOf::Idle,
        _ => EndOf::Another,
    }
}

/// The application: its permissions and its log.
struct Application<'id, T, P> {
    connect: Option<Permission<'id, kind::Connect>>,
    disconnect: Option<Permission<'id, kind::Disconnect>>,
    scan: Option<Permission<'id, kind::Scan>>,
    shutdown: Option<Permission<'id, kind::Shutdown>>,
    log: Log,
    wanted: bool,
    /// The network of the next Connect.
    joins: StaProfile<ModelCaps>,
    retired: Option<Retired<'id, T, P, ToTakeDown>>,
}

impl<'id, T, P> Application<'id, T, P> {
    fn tells(&mut self, told: Told) {
        if matches!(told, Told::GivenUp(_) | Told::Down) {
            self.wanted = false;
        }
        self.log.tells(told);
    }
}

impl<'r, 'id, 's, T, B: FrameRoom> Above<'id, Alone<'r, 'id, 's, B>, T, Infallible>
    for Application<'id, T, StationPermits<Types<'id, 's, B>, ModelCaps>>
{
    type Down = ToTakeDown;

    fn command(
        &mut self,
        takes: impl FnOnce(
            Command<'id, StationAsk<'_, 'id, ModelCaps>>,
        ) -> Result<(), StationRefused<'id>>,
    ) -> Option<Result<(), StationRefused<'id>>> {
        let command = match self.log.asks.front()? {
            Do::Connect => Command::Role(StationAsk::Connect(self.connect.take()?, &self.joins)),
            Do::Disconnect => Command::Role(StationAsk::Disconnect(self.disconnect.take()?)),
            Do::Scan => Command::Role(StationAsk::Scan(self.scan.take()?)),
            Do::ShutDown => Command::ShutDown(self.shutdown.take()?),
            other => panic!("{other:?} is no command"),
        };
        match self.log.asks.pop_front() {
            Some(Do::Connect) => self.wanted = true,
            Some(Do::Disconnect | Do::ShutDown) => self.wanted = false,
            _ => {}
        }
        Some(takes(command))
    }
    fn refused(&mut self, refused: StationRefused<'id>) {
        let StationRefused { ask, why } = refused;
        match ask {
            StationAsked::Connect(permission) => {
                self.connect = Some(permission);
                self.wanted = why == StationRefusal::Linked;
            }
            StationAsked::Disconnect(permission) => self.disconnect = Some(permission),
            StationAsked::Scan(permission) => self.scan = Some(permission),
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
            StationTold::TransitionOver => Told::TransitionOver,
            StationTold::TransitionUnsaid => Told::TransitionUnsaid,
            StationTold::Beacons(beacons) => Told::Beacons(beacons),
            StationTold::Air(air) => Told::Air(air),
            StationTold::Linked(_) => Told::LinkedAgain,
            StationTold::Interrupted { again, .. } => Told::Interrupted {
                after: again.saturating_duration_since(self.log.now),
            },
            StationTold::Down { .. } => Told::Down,
            StationTold::Failed { why, .. } => return self.log.failed.push(why),
        };
        self.tells(told);
    }
    // A frame may come late, to a station that has gone on.
    fn dropped(&mut self, _: StaRxError<Infallible>) {}
    fn compute(&mut self, _: (Operation<'_, StationAsker>, Right<StationAsker>)) {
        panic!("an open network asks for no curve");
    }
    fn completion(&mut self) -> Option<(Completion<StationAsker>, Right<StationAsker>)> {
        None
    }
    fn take_down(&mut self, right: ToTakeDown) {
        self.log.take_down(right);
    }
    fn is_down(&mut self) -> Option<ToTakeDown> {
        self.log.down.take()
    }
    fn retired(
        &mut self,
        retired: Retired<'id, T, StationPermits<Types<'id, 's, B>, ModelCaps>, ToTakeDown>,
    ) {
        assert!(self.retired.replace(retired).is_none(), "it ends once");
        self.tells(Told::Retired);
    }
}

/// The random octets of a radio.
pub enum Draws {
    /// All the same, which the test's network knows.
    Same,
    /// Others at each draw, and others of each radio.
    Differs(u64),
}

impl RandomSource for Draws {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        let Self::Differs(state) = self else {
            octets.fill(3);
            return Ok(());
        };
        for octet in octets {
            // The step of a 64-bit xorshift.
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            *octet = state.to_be_bytes()[3];
        }
        Ok(())
    }
}

/// What `each` makes of the clients `from`.
fn says(from: &[u8], each: fn(u8) -> Vec<u8>) -> Vec<Vec<u8>> {
    from.iter().copied().map(each).collect()
}

/// The most turns between two deadlines, and the most deadlines of one [`Do`]: a rest that does not come
/// is a failure.
const TURNS: usize = 200;
const DEADLINES: usize = 400;

/// What `future`, which waits for nothing, comes to.
pub fn at_once<T>(future: impl Future<Output = T>) -> T {
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(came) = pin!(future).poll(&mut cx) else {
        panic!("the test waits for nothing");
    };
    came
}

/// Run `plan`, and say what it showed.
pub fn shows(plan: &Plan<'_>) -> Shown {
    match plan.by {
        By::Script => shows_over(ByScript, plan),
        By::Engine => shows_over(ByEngine, plan),
    }
}

/// Where the time of a run begins.
const BEGINS: Instant = Instant::from_micros(1);

/// The data's level alone over `late` from `now` on: what comes in it waits for the application's.
fn passes(level: &mut dyn Level, now: Instant, late: Duration) -> Instant {
    let end = now.saturating_add(late);
    let mut now = now;
    let mut passes = 0;
    while let Some(at) = level.until().filter(|at| *at <= end) {
        passes += 1;
        assert!(passes < TURNS, "the level's time does not come");
        now = at.max(now);
        level.is_now(now);
        let _: Signal = level.serves(Pace::Whole);
    }
    level.is_now(end);
    end
}

/// Have `controller` and its `application` play the script of `plan` over `level`, a turn over `lanes` after a
/// turn: how many cuts there were, and the runs that the radio was asked for by their channel.
pub(crate) async fn plays<'id, R, T, L, A>(
    controller: &mut Controller<'_, 'id, R, T, ToTakeDown>,
    lanes: &mut L,
    application: &mut A,
    level: &mut dyn Level,
    plan: &Plan<'_>,
) -> (usize, Vec<u8>, Seen)
where
    R: Roles<'id>,
    L: Lanes<'id, R, T>,
    A: Above<'id, R, T, Infallible, Down = ToTakeDown> + Scripted<'id, R, T>,
    (): EventSink<R::Event>,
{
    let mut at = 0;
    let mut starts = Starts::default();
    let mut rules = Rules::new(
        A::TICKETS,
        match plan.power_save {
            PowerSave::Awake => Clients::Listen,
            PowerSave::Sleeps(_) => Clients::Sleep,
        },
    );
    let mut draws = match &plan.ether {
        Some(end) => Draws::Differs(0x9e37_79b9_7f4a_7c15 >> end.side()),
        None => Draws::Same,
    };
    level.is_now(application.log().now);
    for step in plan.script {
        let mut patience = ms(1_500);
        match *step {
            Do::Network(is) => level.air().there = is,
            Do::Admits(is) => level.air().admits = is,
            Do::Farewell => level.farewell(),
            Do::Authenticate(from) => level.clients_say(&says(from, client::authenticates)),
            Do::Associate(from) => level.clients_say(&says(from, client::associates)),
            Do::Data(from, leaves) => {
                let mut frames = says(from, client::data);
                frames.extend(leaves.map(client::leaves));
                level.clients_say(&frames);
            }
            Do::Stops => level.acts(Act::Stops),
            Do::StartsFail(times) => starts.fail = times,
            Do::Names(ours) => {
                application.names(profile(ours, plan.network, 0));
            }
            Do::Waits(millis) => patience = ms(millis),
            Do::Answers => {
                application.log().answers = true;
                application.log().computed = true;
            }
            Do::Both => application.log().asks.extend([Do::Connect, Do::Start]),
            ask => application.log().asks.push_back(ask),
        }
        let end = application.log().now.saturating_add(patience);
        // A long wait has the deadlines of its beacons and of its attempts too.
        let most = DEADLINES + (patience.as_micros() / 10_000) as usize;
        for deadline in 0.. {
            assert!(deadline < most, "no rest: {:?}", application.log().told);
            let mut until = None;
            for turns in 0.. {
                assert!(
                    turns < TURNS,
                    "turn after turn: {:?}",
                    application.log().told
                );
                let now = passes(level, application.log().now, plan.late);
                application.log().now = now;
                rules.turns();
                let mut cut = Cut::<_, A> {
                    rules: &mut rules,
                    reads: PhantomData,
                    lanes: &mut *lanes,
                    level: &mut *level,
                    starts: &mut starts,
                    cuts: plan.cuts,
                    at: &mut at,
                };
                let asks = application.log().asks.len();
                let turned = turn(
                    controller,
                    &mut cut,
                    application,
                    &mut Beside {
                        engines: &mut software(),
                        random: &mut draws,
                        events: &mut (),
                        now,
                    },
                );
                assert!(
                    application.log().asks.len() == asks || turned.again.is_raised(),
                    "another command may lie behind the one that was taken"
                );
                assert!(
                    !application.log().unread,
                    "a turn asks until no answer is left"
                );
                until = turned.until;
                let acted = level.serves(plan.pace);
                if !acted.is_raised()
                    && !turned.radio.is_raised()
                    && !turned.again.is_raised()
                    && application.log().asks.is_empty()
                    && !application.log().computed
                    && application.log().down.is_none()
                {
                    rules.rest(level.stands().on);
                    break;
                }
            }
            let until = until.into_iter().chain(level.until()).min();
            if let Some(ether) = &plan.ether {
                let now = ether.rests(until.unwrap_or(end).min(end)).await;
                application.log().now = now;
                level.is_now(now);
                for comes in ether.hears(now) {
                    level.hears(comes.on, &comes.frame);
                }
                if now < end {
                    continue;
                }
                break;
            }
            match until {
                Some(until) if until < end => {
                    let now = until.max(application.log().now);
                    application.log().now = now;
                    level.is_now(now);
                }
                Some(_) | None => break,
            }
        }
        if matches!(step, Do::Waits(_)) {
            application.log().now = end;
            level.is_now(end);
        }
    }
    rules.ends();
    (at, starts.asked, rules.seen)
}

/// Run `plan` over the level that `by` makes, from a stopped radio on, and say what it showed. Each lane is whole behind a shutdown.
fn shows_over<X: Radio>(by: X, plan: &Plan<'_>) -> Shown {
    let mut station_lane = Circulation::<
        StationWord<X::Block, ModelCaps>,
        EndWord<X::Block, ModelCaps>,
        STATION_COMMANDS,
    >::new();
    let mut unit_lane = UnitLane::<X::Unit, ModelMeta, 1, UNITS>::new();
    let (station_lane, unit_lane) = (&mut station_lane, &mut unit_lane);
    let test = pin!(branded::<Pools, _>(async |mint, _grant| {
        let shown = generation(async |for_radio| {
            generation(async |for_station| {
                generation(async |for_units| {
                    let mut radio_lane = radio::RadioLane::new();
                    let radio_lane = &mut radio_lane;
                    let radio = radio_lane.split(for_radio);
                    let station = station_lane.split(for_station);
                    let units = unit_lane.split(for_units);
                    let side = RadioSide {
                        radio: radio::RadioEnd {
                            commands: radio.receive,
                            ends: radio.raise,
                        },
                        station: station::RadioEnd {
                            commands: station.receive,
                            ends: station.raise,
                        },
                        units: RadioUnits {
                            desk: UnitDesk::new::<WINDOW, MODEL_PLACES>(
                                units.tickets,
                                Shares::constant::<2, 3, 4>(),
                            ),
                            units: units.send,
                            read: units.take,
                        },
                    };
                    let air = Air::new(plan.network, plan.spacing);
                    let ((shown, retired, radio_up, station_up), side) =
                        by.stands(side, air, |level, block| {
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
                                configuration(
                                    StationChannel::all(
                                        &oer_protocols_radio_regulatory::TEST_DOMAIN,
                                        [1, NETWORK_ON].map(channel),
                                    )
                                    .unwrap(),
                                    plan.silence,
                                    plan.talks,
                                    plan.power_save,
                                ),
                                resources(
                                    places,
                                    station.tickets,
                                    block,
                                    // An open network asks for no curve.
                                    Curve::new(Owner::Lives).1,
                                ),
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
                            let (mut controller, permissions) =
                                Controller::<Alone<'_, '_, '_, X::Block>, _, _>::place(
                                    &mut place,
                                    arbiter,
                                    roles,
                                    RadioTickets::of(radio.tickets),
                                    (plan.radio, ToTakeDown),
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
                            let Permissions { roles, shutdown } = permissions;
                            let mut application = Application {
                                connect: Some(roles.connect),
                                disconnect: Some(roles.disconnect),
                                scan: Some(roles.scan),
                                shutdown: Some(shutdown),
                                log: Log::new(),
                                wanted: false,
                                joins: profile(true, plan.network, plan.talks),
                                retired: None,
                            };
                            let mut lanes = StationLanes {
                                radio: &mut radio_up,
                                station: &mut station_up,
                                units: &mut units_up,
                            };
                            let (at, runs, seen) = at_once(plays(
                                &mut controller,
                                &mut lanes,
                                &mut application,
                                level,
                                plan,
                            ));
                            let stands = level.stands();
                            let shown = Shown {
                                told: application.log.told,
                                failed: application.log.failed,
                                at: application.log.at,
                                links: application.log.links,
                                runs,
                                seen,
                                cuts: at,
                                linked: stands.linked,
                                on: stands.on,
                                wanted: application.wanted,
                                opened: stands.opened,
                                serves: stands.serves,
                                said: level.air().said,
                                aggregates: 0,
                                keys: 0,
                                sent: Vec::new(),
                                unheard: 0,
                            };
                            (shown, application.retired, radio_up, station_up)
                        });
                    let RadioSide {
                        radio,
                        station,
                        mut units,
                    } = side;
                    if let Some(retired) = retired {
                        units.take_read();
                        assert!(units.desk.is_whole(), "each frame went home");
                        let _whole = Circulation::reunite(
                            Ends {
                                send: radio_up.commands,
                                receive: radio.commands,
                                take: radio_up.ends,
                            },
                            retired.radio.into_lane(),
                        );
                        let _whole = Circulation::reunite(
                            Ends {
                                send: station_up.commands,
                                receive: station.commands,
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

/// The agreements of a role whose network talks.
pub static AGREEMENTS: TxBlockAckPolicy = match TxBlockAckPolicy::new(TxBlockAckPolicyValues {
    window: BlockAckWindow::constant::<8>(),
    negotiation_timeout: NonZeroDuration::constant::<100_000>(),
    retry: TxBlockAckRetry {
        attempts: NonZeroU8::new(3).unwrap(),
        interval: ms(20),
    },
    idle: Idleness::After(oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits::constant::<5_000>()),
    member_attempts: NonZeroU8::new(4).unwrap(),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};

static CAPABILITIES: AssociationCapabilities = AssociationCapabilities {
    // A-MPDUs of 64 KiB.
    ht: HtLocalCapabilities::new(
        HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        HtAmpduParameters::from_bytes([0x03]),
    ),
    he: [0; 24],
    wmm: [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0],
};

pub fn configuration<C: InstanceChannel>(
    channels: [C; 2],
    silence: NonZeroDuration,
    talks: u8,
    power_save: PowerSave,
) -> StaConfig<C> {
    let channels = channels.map(|channel| {
        ScanChannel::with_he(
            channel,
            StaHePower {
                power_capability: StaPowerCapability::new(Dbm::new(-11), Dbm::new(20)).unwrap(),
                ul_mu_power: HeUlMuPowerCapability::new([10; 10].map(Dbm::new)).unwrap(),
            },
        )
    });
    StaConfig {
        address: OwnAddress::new(IndividualAddress::new(Eui48::new(OWN)).unwrap()),
        channels: ScanChannels::new(Vec::from(channels).leak()).unwrap(),
        wide_channels: &[],
        dwell: ms(10),
        scan_ends: ScanEnds::BehindTheLast,
        skipped_absences: 3,
        access_point_margin: Decibels::new(6),
        supported_rates: Set::of_each([
            SupportedRate::Dsss1M,
            SupportedRate::Dsss2M,
            SupportedRate::Cck5M5,
            SupportedRate::Cck11M,
        ]),
        basic_rates: Set::of_each([SupportedRate::Dsss1M]),
        association: &CAPABILITIES,
        power_save,
        listen_interval: StationListenInterval::new(10).unwrap(),
        tx_block_ack: (talks != 0).then_some(&AGREEMENTS),
        policy: policy(silence),
    }
}

pub fn resources<'id, 's, B: FrameRoom, C: InstanceChannel>(
    places: StationPlaces<'id, Child<Installation<'id>, 0>>,
    tickets: [station::StationTicket<Scope<'s>>; STATION_COMMANDS],
    block: B,
    curve: Right<StationAsker>,
) -> StationResources<'id, Types<'id, 's, B>, C> {
    StationResources {
        places,
        permits: StationPermits {
            tickets: StationTickets::of(tickets),
            block,
            link: leaked(),
            pairwise: leaked(),
            group: leaked(),
            curve,
        },
    }
}

pub fn profile(ours: bool, network: Network, talks: u8) -> StaProfile<ModelCaps> {
    let format = match talks {
        0 => PhyFormat::NonHt,
        _ => PhyFormat::Ht,
    };
    let ssid = if ours { SSID } else { b"elsewhere" };
    StaProfile {
        ssid: heapless::Vec::from_slice(ssid).unwrap(),
        security: match network {
            Network::Open => StaSecurity::Open,
            Network::Wpa2 => StaSecurity::Wpa2 {
                pmk: Pmk::from_bytes(PMK),
            },
            Network::Wpa2AndWpa3 | Network::Overridden | Network::TransitionOver => {
                StaSecurity::Wpa2AndWpa3 {
                    pmk: Pmk::from_bytes(PMK),
                    credential: credential().into(),
                }
            }
            Network::Wpa3 => StaSecurity::Wpa3 {
                credential: credential().into(),
            },
        },
        phy: StaPhyRequest::new(format.set(), Width::Mhz20).unwrap(),
    }
}
