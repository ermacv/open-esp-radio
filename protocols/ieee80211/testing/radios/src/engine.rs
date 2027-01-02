//! A data level as an image has it: the data engine and the installation's machine over the model of a
//! port, a pass at a time ([`radio::pass`], with the station's lane before and behind it).

use core::num::NonZeroU16;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Wake;

use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer_portable_memory_hand_over::Scope;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, Channel, PhyRate, PortWake, RxMeta, Signal, StartFailure, Station,
    TxPort,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineData, EngineOfStation, FragmentContext, InterfacePolicy, Part, Peer, PeerPlace,
    ReceivePolicy, Rest, Turn,
};
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, Grant, GrantWay, More, NoWay, OnItsOwnHart, Receives, Room,
    Sends, TakesGrant, TakesNone,
};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::Waited;
use oer_protocols_ieee80211_core_installation::keeper::Keeper;
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, RolesLanes as _};
use oer_protocols_ieee80211_runtime::radio::{self, Beside, Others};
use oer_protocols_ieee80211_runtime::station::{self, StationTicket};
use oer_protocols_ieee80211_testing_model::{
    Anomaly, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES,
    ModelBlock, ModelCaps, ModelLent, ModelMeta, ModelPort, ModelRoom, Programmed, StationModel,
};
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::network::{Air, OWN};
use crate::stand::{
    Act, Level, Pace, PortOn, Radio, RadioSide, Stands, UNITS, WINDOW, did, port_on,
};

type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
pub const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type Engine<'e, 'id, 's> = EngineOfStation<
    'e,
    'id,
    Port<'id>,
    OneRate,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
    StationTicket<Scope<'s>>,
>;
type StationPart<'e, 'id> = Part<
    'e,
    'id,
    Port<'id>,
    Station,
    OneRate,
    1,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
    WINDOW,
>;

/// The most passes behind one turn: a radio that does not come to rest is a failure.
pub const PASSES: usize = 100;

/// A network that has nothing to send and takes nothing.
pub struct Nobody;

impl<const PEERS: usize> Receives<ModelLent, PEERS> for Nobody {
    fn round_begins(&mut self) {}
    type Cell<'n>
        = TakesNone
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<PEERS>) -> Room {
        Room::NoneYet
    }
    fn give(&mut self, _: Peer<PEERS>, _: First, _: NonZeroU16) -> Gives<TakesNone, TakesNone> {
        Gives::NoneYet
    }
    fn places(&mut self, _: Peer<PEERS>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl<const PEERS: usize> Sends<ModelRoom, PEERS, MSDU> for Nobody {
    /// It raises nothing, so it is granted none.
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, _: Peer<PEERS>, _: Eui48, _: Duration) {}
    fn left(&mut self, _: Peer<PEERS>) {}
    fn raised(&mut self, _into: &mut QueueSet<PEERS>) {}
    type Way<'n>
        = NoWay
    where
        Self: 'n;

    /// Nothing was raised.
    fn way(&mut self, _: Peer<PEERS>) -> GrantWay<NoWay> {
        GrantWay::Taken
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        None
    }
}

impl NetworkWake for Nobody {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> NetworkReady {
        NetworkReady::default()
    }
}

/// What stands behind the engine of a radio: a network, and the time that it is told.
pub trait Behind<const PEERS: usize>:
    Sends<ModelRoom, PEERS, MSDU> + Receives<ModelLent, PEERS> + NetworkWake
{
    /// The data's level has a pass at `now`.
    fn is_now(&mut self, now: Instant);
    /// When it wants a pass though nothing came.
    fn deadline(&self) -> Option<Instant>;
    /// A release asks it to stop, and [`Self::stopped`] says that it did.
    fn stops(&mut self);
    /// Raised once, when it did.
    fn stopped(&mut self) -> Signal;
    /// Its binding to the radio ends: it gives back what it holds of the port's.
    fn binding_ends(&mut self);
}

/// How many frames a burst of [`Talks`] has, and how far apart two of them are.
const BURST: u8 = 4;
const APART: Duration = Duration::from_millis(10);

/// A network that takes nothing, and that has a few bursts of best-effort data for the peer that was linked last.
pub struct Talks<const PEERS: usize> {
    pub now: Instant,
    /// The bursts that are left, and how far apart two of them are, the first behind the link.
    left: u8,
    apart: Duration,
    /// Whom it is for, at which address, and when the next one comes.
    linked: Option<(Peer<PEERS>, Eui48, Instant)>,
    /// The frames of the last burst that no buffer was lent for.
    waits: u8,
    stopped: Signal,
    lent: VecDeque<Grant<ModelRoom, PEERS, MSDU>>,
}

impl<const PEERS: usize> Talks<PEERS> {
    pub const fn of(bursts: u8) -> Self {
        Self::each(bursts, APART)
    }

    /// The same, so far apart.
    pub const fn each(bursts: u8, apart: Duration) -> Self {
        Self {
            apart,
            now: Instant::EPOCH,
            left: bursts,
            linked: None,
            waits: 0,
            stopped: Signal::Quiet,
            lent: VecDeque::new(),
        }
    }
}

impl<const PEERS: usize> Behind<PEERS> for Talks<PEERS> {
    fn is_now(&mut self, now: Instant) {
        self.now = now;
    }
    /// When its next burst comes.
    fn deadline(&self) -> Option<Instant> {
        let (_, _, next) = self.linked.filter(|_| self.left != 0)?;
        Some(next)
    }
    /// At once.
    fn stops(&mut self) {
        self.stopped = Signal::Raised;
    }
    fn stopped(&mut self) -> Signal {
        core::mem::take(&mut self.stopped)
    }
    /// It answers each buffer in the pass behind the one that lent it, and takes no unit.
    fn binding_ends(&mut self) {}
}

impl<const PEERS: usize> Receives<ModelLent, PEERS> for Talks<PEERS> {
    fn round_begins(&mut self) {}
    type Cell<'n>
        = TakesNone
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<PEERS>) -> Room {
        Room::NoneYet
    }
    fn give(&mut self, _: Peer<PEERS>, _: First, _: NonZeroU16) -> Gives<TakesNone, TakesNone> {
        Gives::NoneYet
    }
    fn places(&mut self, _: Peer<PEERS>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl<const PEERS: usize> Sends<ModelRoom, PEERS, MSDU> for Talks<PEERS> {
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, _: Duration) {
        // Nothing of it is for an access point's group.
        if IndividualAddress::new(station).is_some() {
            self.linked = Some((peer, station, self.now.saturating_add(self.apart)));
        }
    }
    fn left(&mut self, _: Peer<PEERS>) {
        (self.linked, self.waits) = (None, 0);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        let Some((peer, _, next)) = &mut self.linked else {
            return;
        };
        if self.left != 0 && *next <= self.now {
            self.left -= 1;
            self.waits += BURST;
            *next = self.now.saturating_add(self.apart);
            into.insert(QueueId::new(*peer, WmmUserPriority::UP0));
        }
    }
    type Way<'n>
        = &'n mut Self
    where
        Self: 'n;

    fn way(&mut self, _: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        GrantWay::Free(self)
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        let mut grant = self.lent.pop_front()?;
        let Some(left) = self.waits.checked_sub(1) else {
            return Some(grant.unused());
        };
        self.waits = left;
        let to = self.linked.map_or([0xff; 6], |(_, to, _)| to.octets());
        let header = [&to[..], &OWN, &[0x08, 0x00]].concat();
        grant.frame()[..header.len()].copy_from_slice(&header);
        let more = More::of(left);
        Some(grant.written(Length::constant::<40>(), more))
    }
}

impl<const PEERS: usize> TakesGrant<ModelRoom, PEERS, MSDU> for &mut Talks<PEERS> {
    fn grant(self, grant: Grant<ModelRoom, PEERS, MSDU>) {
        self.lent.push_back(grant);
    }
}

impl<const PEERS: usize> NetworkWake for Talks<PEERS> {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> NetworkReady {
        let due = self.deadline().is_some_and(|next| next <= self.now);
        let sends = if due || !self.lent.is_empty() {
            Signal::Raised
        } else {
            Signal::Quiet
        };
        NetworkReady {
            sends,
            ..NetworkReady::default()
        }
    }
}

impl BackoffSource for Nobody {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// The controller's end of the engine: what it hears goes up through the lane.
pub type Up<'p, 'u, const PEERS: usize = 1> =
    level::Up<'p, Scope<'u>, ModelLent, ModelMeta, PEERS, UNITS>;

/// The parties beside the engine and the controller, and what a pass had to tell them.
#[derive(Default)]
pub struct Parties {
    /// The network is to stop.
    pub network_stops: Signal,
    /// Its binding is to end.
    pub binding_ends: Signal,
}

impl Beside for &mut Parties {
    fn stop_network(&mut self) {
        self.network_stops = Signal::Raised;
    }
    fn end_binding(&mut self) {
        self.binding_ends = Signal::Raised;
    }
    fn held(&mut self, _: Waited) {}
}

/// What woke the level's task.
#[derive(Default)]
pub struct Woken(pub AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The radio with this level.
pub struct ByEngine;

impl Radio for ByEngine {
    type Block = ModelBlock;
    type Unit = ModelLent;

    fn stands<'p, 'r, 's, 'u, R>(
        self,
        side: RadioSide<'p, 'r, 's, 'u, ModelBlock, ModelLent>,
        air: Air,
        body: impl FnOnce(&mut dyn Level, ModelBlock) -> R,
    ) -> (R, RadioSide<'p, 'r, 's, 'u, ModelBlock, ModelLent>) {
        let test = pin!(left_as_it_stands::<StationModel, _>(async move |mint| {
            let RadioSide {
                mut radio,
                station,
                units,
            } = side;
            let install: oer_protocols_ieee80211_contracts_lower_mac::Install<'_, _> =
                mint.into_pools();
            let mut port = Port::new(install.key, port_on(1));
            let block = port.lend_block().expect("nobody has one yet");
            let mut fragments = [const { FragmentContext::new() }; 3];
            let mut place = MaybeUninit::uninit();
            let engine = Engine::place(
                &mut place,
                (
                    oer_protocols_ieee80211_core_datapath::engine::OneShare,
                    oer_protocols_ieee80211_core_datapath::engine::Lending {
                        section: 8,
                        left_free: 4,
                    },
                ),
                ReceivePolicy {
                    late: Duration::from_millis(10),
                    first: Duration::from_millis(60),
                    gap: NonZeroDuration::constant::<100_000>(),
                    reassembly: Duration::from_millis(500),
                },
                (
                    IndividualAddress::new(Eui48::new(OWN)).unwrap(),
                    InterfacePolicy {
                        bss: BssData::unknown(),
                        rts: RtsThreshold::Off,
                        agreements: BankShare::new(u8::try_from(MODEL_AGREEMENTS).unwrap()),
                        rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                    },
                ),
                install.data,
                install.gate,
                &mut fragments,
            );
            let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
            let (machine, live) =
                MachineOf::<Port<'_>>::place(&mut machine, install.stopped, install.right);
            let mut keeper = MaybeUninit::uninit();
            let mut level = Passes {
                radio: radio::Level {
                    keeper: Keeper::place(&mut keeper, live),
                    mover: Mover::<PortOn>::place(&mut mover),
                    machine,
                    lane: &mut radio,
                },
                station,
                up: Up::new(units),
                engine,
                port: &mut port,
                parties: Parties::default(),
                air,
                owed: Rest::Event,
                until: None,
                now: Instant::from_micros(0),
                woken: Arc::default(),
                acted: false,
            };
            let shown = body(&mut level, block);
            let Passes { station, up, .. } = level;
            let units = up.into_units();
            let side = RadioSide {
                radio,
                station,
                units,
            };
            (shown, side)
        }));
        let mut cx = Context::from_waker(Waker::noop());
        let Poll::Ready(shown) = Future::poll(test, &mut cx) else {
            panic!("the level waits for nothing");
        };
        shown
    }
}

struct Passes<'a, 'e, 'p, 'r, 's, 'u, 'id> {
    radio: radio::Level<'a, 'p, 'id, Scope<'r>, Port<'id>>,
    station: station::RadioEnd<'p, Scope<'s>, ModelBlock, ModelCaps>,
    up: Up<'p, 'u>,
    engine: Occupied<'e, Engine<'e, 'id, 's>>,
    port: &'a mut Port<'id>,
    parties: Parties,
    air: Air,
    owed: Rest,
    /// When a move that is under way wants its turn.
    until: Option<Instant>,
    now: Instant,
    woken: Arc<Woken>,
    /// It did something between two reads.
    acted: bool,
}

impl Passes<'_, '_, '_, '_, '_, '_, '_> {
    /// The channel that the port stands on, while the radio runs.
    fn on(&mut self) -> Option<Channel> {
        let EngineData::Flowing(_) = self.engine.data() else {
            return None;
        };
        let record = self.port.record().iter().rev();
        record.copied().find_map(|programmed| match programmed {
            Programmed::Channel(channel) => Some(channel),
            _ => None,
        })
    }

    fn lands(&mut self, frame: &[u8]) {
        if let Some(on) = self.on() {
            self.port.land(frame, RxMeta::unavailable(on));
        }
    }

    /// A pass, and what the air does with it: whether anything came of it.
    fn pass(&mut self) -> bool {
        self.port.set_clock(self.now);
        self.up.take_read();
        self.woken.0.store(false, Ordering::SeqCst);
        let waker = Waker::from(Arc::clone(&self.woken));
        let cx = &mut Context::from_waker(&waker);
        let came = radio::Came {
            data: data::Came::poll(self.port, &mut Nobody, cx, self.now)
                .worked_on(self.engine.reading()),
            network_stopped: core::mem::take(&mut self.parties.network_stops),
        };
        let mut turn = Turn::<Port<'_>, (Nobody, (), Up<'_, '_>, Nobody)> {
            port: self.port,
            network: &mut Nobody,
            events: &mut (),
            told: &mut self.up,
            draws: &mut Nobody,
            now: self.now,
        };
        let owed = self
            .station
            .take_commands(&mut *self.engine, self.owed, &mut turn);
        let mut others = Others {
            parties: &mut self.parties,
            end: |_| {},
            room: |_| {},
        };
        let served = radio::pass(
            &mut self.radio,
            came,
            &mut *self.engine,
            owed,
            &mut turn,
            &mut others,
            cx,
        );
        let given = self
            .station
            .give_ends(&mut *self.engine, served.data, &mut turn);
        self.owed = given.data;
        self.until = served.until;
        let gave = self.up.gave();
        let mut acted = came != radio::Came::default()
            || [served.controller, given.controller, gave]
                .into_iter()
                .any(Signal::is_raised)
            || self.owed == Rest::Round
            || self.parties.network_stops.is_raised()
            || self.woken.0.load(Ordering::SeqCst);
        // What went out is answered at once.
        let went = core::mem::take(self.port.published_mut());
        for frame in went.iter().flat_map(|publication| &publication.frames) {
            acted = true;
            let Some(on) = self.on() else { continue };
            if let Some(answer) = self.air.hears(self.now, on, frame) {
                self.lands(&answer);
            }
        }
        if let Some(message) = self.air.due(self.now) {
            acted = true;
            self.lands(&message);
        }
        acted
    }
}

impl Level for Passes<'_, '_, '_, '_, '_, '_, '_> {
    /// A pass takes what lies in both lanes.
    fn acts(&mut self, act: Act) {
        match act {
            Act::Stops => self.port.raise(Anomaly::MacFatal),
            Act::MoveFails => self.port.fail_retune(),
            Act::Radio | Act::Station | Act::MoveStays => {}
        }
        self.acted |= self.pass();
    }

    fn serves(&mut self, pace: Pace) -> Signal {
        let mut acted = core::mem::take(&mut self.acted);
        if pace == Pace::One {
            return did(self.pass() || acted);
        }
        // The first one takes what was asked, of which the next one shows what came.
        let mut quiet = 0;
        for _ in 0..PASSES {
            if self.pass() {
                (acted, quiet) = (true, 0);
            } else {
                quiet += 1;
            }
            if quiet == 2 {
                return did(acted);
            }
        }
        panic!("pass after pass");
    }

    fn until(&mut self) -> Option<Instant> {
        let of = [
            self.until,
            self.engine.deadline(),
            self.port.deadline(),
            self.air.deadline(),
        ];
        of.into_iter().flatten().min()
    }

    fn is_now(&mut self, now: Instant) {
        self.now = now;
    }

    fn fails_the_next_start(&mut self) {
        self.port.fail_start(StartFailure::Channel);
    }

    fn air(&mut self) -> &mut Air {
        &mut self.air
    }

    fn farewell(&mut self) {
        let farewell = self.air.farewell();
        self.lands(&farewell);
    }

    fn stands(&mut self) -> Stands {
        let on = matches!(self.engine.data(), EngineData::Flowing(_));
        let part = self.engine.interface::<StationPart<'_, '_>>();
        let linked =
            part.is_some_and(|mut part| matches!(part.access_point(), PeerPlace::Linked(_)));
        Stands {
            on,
            linked,
            serves: false,
            opened: None,
        }
    }
}
