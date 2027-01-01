//! One radio that is a station and an access point, a network behind each: the engine of both over the
//! model of a port, and two pairs of ends. The networks are played by hand.

use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Wake;

use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Index;
use oer_portable_values_power::Dbm;
use oer_protocols_bridges_ieee80211_ethernet as bridge;
use oer_protocols_bridges_ieee80211_ethernet::{Interface, Lanes, Marks, RadioEnd};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, AccessPointReceive, BackoffDraw, BackoffSource, Channel,
    ChannelWidth, GateNow, InterfaceProtection, LinkMetric, PhyRate, PortPools, RadioPort,
    ReceiveRule as Rule, RegulatedChannel, RxMeta, RxMetadata, Signal, StartPoll,
    Station as StationRole, StationReceive, SupportedChannel, SupportedFilter, TxPort as _,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    BothAddresses, Carrying, Client, EngineData, EngineOfBoth, FragmentContext, InterfacePolicy,
    NewLink, Part, PeerPlace, ReceivePolicy, ReceiveRule, Rest, StationLink, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::{OnItsOwnHart, Sends};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, ClientLink, LinkRates, PeerLink};
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelCaps,
    ModelLent, ModelPort, ModelRoom, StationAccessPointModel,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_network_contracts_ethernet::{
    Answer as FrameAnswer, CopyPlace, FramePort, FrameSource as _, Keep, Lent, LinkState, More,
    PortWakes as _, Priority, Way,
};
use oer_protocols_network_wire::ip::Dscp;
use oer_protocols_radio_contracts_installation::Mint;

const CLIENTS: usize = 2;
/// The station's access point, the clients and the group.
const PEERS: usize = CLIENTS + 2;
const WINDOW: usize = MODEL_PLACES - 1;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The buffers that the engine lends at once: as many as the station's network has room for, and fewer
/// than the access point's.
const LENT: usize = 2;
const MORE: usize = 3;
const UNITS: usize = 2;
const COPIES: usize = 1;
const fn lane(buffers: usize) -> usize {
    buffers + PEERS + UNITS + COPIES + 1
}
const STATION_LANE: usize = lane(LENT);
const ACCESS_POINT_LANE: usize = lane(MORE);

type Layout = StationAccessPointModel<CLIENTS>;
type Model<'id> = ModelPort<'id, Layout, MODEL_PLACES, Frame, TxList<PEERS>>;
type Engine<'r, 'id> = EngineOfBoth<
    'r,
    'id,
    Model<'id>,
    OneRate,
    PEERS,
    CLIENTS,
    LENT,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
>;
type PartOf<'r, 'id, I, const COUNT: usize, const GROUPS: usize> =
    Part<'r, 'id, Model<'id>, I, OneRate, COUNT, GROUPS, MODEL_AGREEMENTS, MODEL_PLACES, WINDOW>;
type Station<'r, 'id> = PartOf<'r, 'id, StationRole, 1, MODEL_GROUPS>;
/// Its group's key places are its group's.
type AccessPoint<'r, 'id> = PartOf<'r, 'id, AccessPointRole, CLIENTS, 0>;

type Between<const BUFFERS: usize, const LANE: usize> = Lanes<
    ModelRoom,
    ModelLent,
    Place,
    PEERS,
    MSDU,
    BUFFERS,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;
type Radio<'p, const BUFFERS: usize, const LANE: usize> = bridge::Radio<
    'p,
    ModelRoom,
    ModelLent,
    Place,
    PEERS,
    MSDU,
    BUFFERS,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;
type Port<'p, const BUFFERS: usize, const LANE: usize> = bridge::Port<
    'p,
    ModelRoom,
    ModelLent,
    Place,
    PEERS,
    MSDU,
    BUFFERS,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;
type Both<'b, 'p> =
    bridge::Both<'b, Radio<'p, LENT, STATION_LANE>, Radio<'p, MORE, ACCESS_POINT_LANE>, CLIENTS>;

/// The lesser network's room is the radio's.
const _: () = {
    if <Both<'_, '_> as Sends<ModelRoom, PEERS, MSDU>>::BUFFERS != LENT {
        panic!("the engine may have every buffer out for one interface");
    }
};

struct Place([u8; 60]);

impl CopyPlace for Place {
    const OCTETS: usize = 60;

    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// The station's address and its access point's; our own access point's and its clients'.
const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
const UPPER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const OWN: [u8; 6] = [2, 0, 0, 0, 0, 3];
const CLIENT: [u8; 6] = [2, 0, 0, 0, 0, 4];
/// The EtherType of every frame here.
const TYPE: [u8; 2] = [0x88, 0xb5];
const NOW: Instant = Instant::from_micros(1);

fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

fn channel() -> Channel {
    Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap()
}

/// What wakes the data's level for its networks, as a composition joins the two.
struct Wakes<'a, 'b, 'p>(&'a mut Both<'b, 'p>);

impl NetworkWake for Wakes<'_, '_, '_> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |ready: Poll<()>| match ready {
            Poll::Ready(()) => Signal::Raised,
            Poll::Pending => Signal::Quiet,
        };
        NetworkReady {
            sends: signal(self.0.poll_sends(cx)),
            receives: signal(self.0.poll_receives(cx)),
        }
    }
}

struct NoDraw;

impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

type Desk = UnitDesk<(), 1>;

/// A controller that hears nothing in this test.
struct Controller(Desk);

impl<'id, L: AsRef<[u8]>, M: RxMetadata> Told<'id, L, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.0
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.0
    }
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<(), 1>, PEERS>) {
        self.0.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.0.back(stranger.read());
    }
}

/// Whether the data's task was woken.
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Woken {
    fn new() -> (Arc<Self>, Waker) {
        let woken = Arc::new(Self(AtomicBool::new(false)));
        (woken.clone(), Waker::from(woken))
    }

    fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

type Section<'t, 'b, 'p, 'id> = Turn<'t, Model<'id>, (Both<'b, 'p>, (), Controller, NoDraw)>;

/// What a section is lent, of `$both` over `$port`.
macro_rules! turn {
    ($both:expr, $port:expr) => {
        Section {
            port: &mut $port,
            network: &mut $both,
            events: &mut (),
            told: &mut Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())),
            draws: &mut NoDraw,
            now: NOW,
        }
    };
}

/// The data's level works until nothing is left, and hears of what comes by `$cx`.
macro_rules! pass {
    ($engine:expr, $both:expr, $port:expr, $cx:expr) => {{
        let (mut owed, mut passes) = (Rest::Event, 0);
        loop {
            let came = Came::poll(&mut $port, &mut Wakes(&mut $both), $cx, NOW);
            if came.is_empty() && owed == Rest::Event {
                break;
            }
            // What is told and never taken would hold the level for good.
            passes += 1;
            assert!(passes < 100, "the level does not rest: {came:?}");
            let mut turn = turn!($both, $port);
            owed = data::turn(&mut $engine, owed, came, &mut turn);
        }
    }};
}

fn peer_link(ends: DataLinkEnds) -> PeerLink {
    PeerLink {
        ends,
        retry: None,
        ht: None,
        windows: [None; 8],
        management: FrameProtection::Unprotected,
        sleeps: Duration::ZERO,
    }
}

fn rates() -> LinkRates {
    LinkRates {
        peer: OneRate::peer().unwrap(),
        metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
    }
}

fn policy() -> InterfacePolicy<ModelCaps, PhyRate> {
    InterfacePolicy {
        bss: BssData::unknown(),
        rts: RtsThreshold::Off,
        agreements: BankShare::new(MODEL_AGREEMENTS as u8),
        rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
    }
}

/// A data frame of one octet of payload, `number`, from the station's access point.
fn from_upper(sequence: u16, number: u8) -> Vec<u8> {
    frame(0x02, [STATION, UPPER, UPPER], sequence, number)
}

/// The same from our access point's client, to somebody behind us.
fn from_client(sequence: u16, number: u8) -> Vec<u8> {
    frame(0x01, [OWN, CLIENT, UPPER], sequence, number)
}

fn frame(direction: u8, addresses: [[u8; 6]; 3], sequence: u16, number: u8) -> Vec<u8> {
    let mut frame = vec![0x08, direction, 0, 0];
    frame.extend(addresses.concat());
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
    frame.extend(TYPE);
    frame.extend([number; 40]);
    frame
}

/// `$act` over an engine of both whose data flows, the station linked and one client: the ends of the radio's two
/// networks, and the ports of each.
macro_rules! on_radio {
    (|$engine:ident, $both:ident, $station:ident, $access_point:ident, $model:ident| $act:block) => {{
        let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(channel()))
            .unwrap();
        let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
        let test = pin!(left_as_it_stands(
            async |mint: Mint<'_, PortPools<Layout>>| {
                let install = mint.into_pools();
                let mut $model = Model::new(install.key, on);
                let mut cx = Context::from_waker(Waker::noop());
                let starting = $model.start(install.stopped, on, NOW);
                let Ok(StartPoll::Running(running)) = $model.poll_start(starting, &mut cx, NOW)
                else {
                    panic!("the model starts at once");
                };
                let mut slot = MaybeUninit::uninit();
                let mut fragments = [const { FragmentContext::new() }; 3];
                let mut $engine = Engine::place(
                    &mut slot,
                    (
                        oer_protocols_ieee80211_core_datapath::engine::OneShare,
                        oer_protocols_ieee80211_core_datapath::engine::Lending {
                            section: 2,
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
                        BothAddresses::new(address(STATION), address(OWN)).unwrap(),
                        policy(),
                        policy(),
                    ),
                    install.data,
                    install.gate,
                    &mut fragments,
                );
                let waker = AtomicWaker::new;
                let mut upper: Between<LENT, STATION_LANE> =
                    Lanes::new(waker(), waker(), waker(), waker(), waker(), waker());
                let mut lower: Between<MORE, ACCESS_POINT_LANE> =
                    Lanes::new(waker(), waker(), waker(), waker(), waker(), waker());
                let mut of_upper = (MaybeUninit::uninit(), MaybeUninit::uninit());
                let mut of_lower = (MaybeUninit::uninit(), MaybeUninit::uninit());
                let (one, $station) = upper.split(
                    Box::leak(Box::new(Marks::new())),
                    (&mut of_upper.0, &mut of_upper.1),
                    Interface::Station,
                );
                let (other, $access_point) = lower.split(
                    Box::leak(Box::new(Marks::new())),
                    (&mut of_lower.0, &mut of_lower.1),
                    Interface::AccessPoint,
                );
                let mut $both: Both<'_, '_> = bridge::Both::new(one, other);

                let EngineData::Rested(rested) = $engine.data() else {
                    panic!("the data rests");
                };
                let ((), _) = rested.flows(&running).interface::<Station<'_, '_>>().gate(
                    &mut turn!($both, $model),
                    |gate, port| {
                        let GateNow::Shut(shut) = gate else {
                            panic!("the gate is shut");
                        };
                        let _open = shut.open(port, &running);
                    },
                );
                links_station!($engine, $both, $model);
                let mut data = $engine.interface::<AccessPoint<'_, '_>>().unwrap();
                let ReceiveRule::Off(off) = data.rule() else {
                    panic!("no rule is set");
                };
                let filter = SupportedFilter::new(Rule::BSS_MEMBER).unwrap();
                off.set(
                    &AccessPointReceive { filter },
                    InterfaceProtection::Open,
                    &mut $model,
                );
                let PeerPlace::Free(place) = data.client(Client::of_index(Index::FIRST)) else {
                    panic!("no client is there");
                };
                let ends = DataLinkEnds::to_client(address(CLIENT), address(OWN), PeerQos::Qos);
                let link = ClientLink {
                    link: peer_link(ends),
                    rates: rates(),
                };
                let _ = place.link(link, Carrying::Carrying, &mut turn!($both, $model));

                $act
            }
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Future::poll(test, &mut cx).is_ready());
    }};
}

/// The station has its access point's link.
macro_rules! links_station {
    ($engine:expr, $both:expr, $model:expr) => {{
        let mut data = $engine.interface::<Station<'_, '_>>().unwrap();
        if let ReceiveRule::Off(off) = data.rule() {
            off.set(
                &StationReceive::OtherBssManagement,
                InterfaceProtection::Open,
                &mut $model,
            );
        }
        let PeerPlace::Free(place) = data.access_point() else {
            panic!("no link is there");
        };
        let ends = DataLinkEnds::to_access_point(
            OwnAddress::new(address(STATION)),
            Bssid::new(address(UPPER)).unwrap(),
            PeerQos::NonQos,
        );
        let link = StationLink {
            bss: BssData::unknown(),
            rates: rates(),
            link: NewLink {
                data: peer_link(ends),
                first: SequenceNumber::ZERO,
            },
        };
        let _ = place.link(link, Carrying::Carrying, &mut turn!($both, $model));
    }};
}

/// The next turn of a network's, as its port registers it.
fn look<const BUFFERS: usize, const LANE: usize>(port: &mut Port<'_, BUFFERS, LANE>) -> Poll<()> {
    port.register(&mut Context::from_waker(Waker::noop()))
}

/// The priority of what the access point's network sends, of another category than the station's: a buffer
/// that is not answered holds its category for every peer.
fn voice() -> Priority {
    <Port<'_, LENT, STATION_LANE> as FramePort>::priority(Dscp::new(46).unwrap())
}

/// A frame of the network's waits for `to`.
fn raise<const BUFFERS: usize, const LANE: usize>(
    port: &mut Port<'_, BUFFERS, LANE>,
    to: [u8; 6],
    priority: Priority,
) {
    assert!(matches!(
        port.raise(Eui48::new(to), priority),
        Way::Raised(_)
    ));
}

/// The network writes one octet, `number`, for `to` in the buffer that it is lent, if it is lent one.
fn write<const BUFFERS: usize, const LANE: usize>(
    port: &mut Port<'_, BUFFERS, LANE>,
    (from, to): ([u8; 6], [u8; 6]),
    number: u8,
) -> Lent {
    let lent = port.lend(|_, slot| {
        let octets = slot.octets();
        octets[..15].copy_from_slice(&[&to[..], &from, &TYPE, &[number]].concat());
        FrameAnswer::Written {
            frame: slot.filled(15).unwrap(),
            more: More::NONE,
        }
    });
    port.flush();
    lent
}

/// The first octets of the frames that the network is shown now, each let go as it is read.
fn read<const BUFFERS: usize, const LANE: usize>(port: &mut Port<'_, BUFFERS, LANE>) -> Vec<u8> {
    let mut seen = Vec::new();
    loop {
        let before = seen.len();
        let _taken = port.take_frame(|frame, _| {
            seen.push(frame.payload[0]);
            Keep::Drop
        });
        if seen.len() == before {
            return seen;
        }
    }
}

/// Address 1 of each frame that went, and its payload's octet, behind a QoS Control field where the peer
/// has QoS.
fn went(model: &Model<'_>) -> Vec<([u8; 6], u8)> {
    let frames = model.published().iter().map(|went| &went.frames[0]);
    frames
        .map(|mpdu| {
            let payload = if mpdu[0] == 0x88 { 34 } else { 32 };
            (mpdu[4..10].try_into().unwrap(), mpdu[payload])
        })
        .collect()
}

fn land(model: &mut Model<'_>, unit: &[u8]) {
    model.land(unit, RxMeta::unavailable(channel()));
}

/// What either network sends goes over its own interface, and each reads what came over it and no more.
#[test]
fn the_frames_of_two_interfaces_do_not_mix() {
    on_radio!(|engine, both, station, access_point, model| {
        let mut cx = Context::from_waker(Waker::noop());
        pass!(engine, both, model, &mut cx);
        assert!(look(station).is_ready() && look(access_point).is_ready());
        assert_eq!(station.link().state, LinkState::Up);
        // The station's network has its access point alone, and the other its client.
        assert_eq!(
            access_point.raise(Eui48::new(UPPER), Priority::BEST_EFFORT),
            Way::Nowhere
        );
        raise(station, CLIENT, Priority::BEST_EFFORT);
        raise(access_point, CLIENT, voice());
        pass!(engine, both, model, &mut cx);
        assert!(look(station).is_ready() && look(access_point).is_ready());
        assert_eq!(write(station, (STATION, CLIENT), 1), Lent::One);
        assert_eq!(write(station, (STATION, CLIENT), 9), Lent::None);
        assert_eq!(write(access_point, (OWN, CLIENT), 2), Lent::One);
        assert_eq!(write(access_point, (OWN, CLIENT), 9), Lent::None);
        pass!(engine, both, model, &mut cx);
        let mut frames = went(&model);
        frames.sort_unstable();
        assert_eq!(frames, [(UPPER, 1), (CLIENT, 2)]);

        land(&mut model, &from_client(1, 3));
        land(&mut model, &from_upper(1, 4));
        pass!(engine, both, model, &mut cx);
        assert_eq!((read(station), read(access_point)), (vec![4], vec![3]));
        pass!(engine, both, model, &mut cx);
        // The next round takes what came home.
        let _ = engine.received(&mut turn!(both, model));
        assert_eq!(model.places_held(), 0);
    });
}

/// A station's network that reads nothing keeps its lane full. The access point's hears its client all the
/// same, and gets the buffers.
#[test]
fn a_full_lane_of_one_stops_the_other_in_nothing() {
    on_radio!(|engine, both, station, access_point, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        pass!(engine, both, model, &mut cx);
        assert!(look(station).is_ready() && look(access_point).is_ready());
        for number in 1..=3 {
            land(&mut model, &from_upper(number, number as u8));
        }
        pass!(engine, both, model, &mut cx);
        for number in 1..=4 {
            land(&mut model, &from_client(number, 10 + number as u8));
            pass!(engine, both, model, &mut cx);
            assert_eq!(read(access_point), [10 + number as u8]);
            raise(access_point, CLIENT, voice());
            pass!(engine, both, model, &mut cx);
            assert_eq!(write(access_point, (OWN, CLIENT), number as u8), Lent::One);
            pass!(engine, both, model, &mut cx);
        }
        assert_eq!(went(&model).len(), 4);
        // What waited for the full lane was not lost: the freed cell wakes the radio for it.
        woken.take();
        assert_eq!(read(station), [1, 2]);
        assert!(woken.take());
        pass!(engine, both, model, &mut cx);
        assert_eq!(read(station), [3]);
        pass!(engine, both, model, &mut cx);
        // The next round takes what came home.
        let _ = engine.received(&mut turn!(both, model));
        assert_eq!(model.places_held(), 0);
    });
}

/// Either network wakes the radio by what it raises and by what it answers, whichever was asked first.
#[test]
fn either_network_wakes_the_radio() {
    on_radio!(|engine, both, station, access_point, model| {
        let (woken, waker) = Woken::new();
        let mut cx = Context::from_waker(&waker);
        pass!(engine, both, model, &mut cx);
        assert!(look(station).is_ready() && look(access_point).is_ready());
        for _ in 0..2 {
            pass!(engine, both, model, &mut cx);
            woken.take();
            raise(station, UPPER, Priority::BEST_EFFORT);
            assert!(woken.take());
            pass!(engine, both, model, &mut cx);
            assert_eq!(write(station, (STATION, UPPER), 1), Lent::One);
            assert!(woken.take());
            pass!(engine, both, model, &mut cx);
            woken.take();
            raise(access_point, CLIENT, voice());
            assert!(woken.take());
            pass!(engine, both, model, &mut cx);
            assert_eq!(write(access_point, (OWN, CLIENT), 2), Lent::One);
            assert!(woken.take());
        }
        pass!(engine, both, model, &mut cx);
        assert_eq!(went(&model).len(), 4);
    });
}

/// The station's link ends and its network is taken down with a buffer lent and a frame unread: both come
/// home, and the access point's network goes on over its link. A station that joins again finds its port.
#[test]
fn the_end_of_one_touches_nothing_of_the_other() {
    on_radio!(|engine, both, station, access_point, model| {
        let mut cx = Context::from_waker(Waker::noop());
        let free = model.buffers_free().get();
        pass!(engine, both, model, &mut cx);
        assert!(look(station).is_ready() && look(access_point).is_ready());
        let up = access_point.link();
        let mut given = Some(Place([0; 60]));
        access_point.take_places(|| given.take());
        raise(station, UPPER, Priority::BEST_EFFORT);
        raise(access_point, CLIENT, voice());
        land(&mut model, &from_upper(1, 1));
        pass!(engine, both, model, &mut cx);
        assert_eq!(model.buffers_free().get(), free - 2, "one is lent to each");
        {
            let mut data = engine.interface::<Station<'_, '_>>().unwrap();
            let PeerPlace::Linked(place) = data.access_point() else {
                panic!("the link is there");
            };
            let _ = place.unlink(&mut turn!(both, model));
        }
        let mut home = false;
        for _ in 0..4 {
            home |= station.poll_home(&mut cx, |_| {}).is_ready();
            pass!(engine, both, model, &mut cx);
        }
        assert!(home && both.station().poll_end_copies(&mut cx).is_ready());
        // The next round takes what came home.
        let _ = engine.received(&mut turn!(both, model));
        assert_eq!(model.places_held(), 0, "the unread frame is home");
        assert_eq!(
            model.buffers_free().get(),
            free - 1,
            "the station's buffer is home"
        );

        assert_eq!(access_point.link(), up);
        assert_eq!(write(access_point, (OWN, CLIENT), 2), Lent::One);
        land(&mut model, &from_client(1, 3));
        model.keep_joined();
        model.land_joined(&from_client(2, 4), RxMeta::unavailable(channel()));
        pass!(engine, both, model, &mut cx);
        assert_eq!(went(&model), [(CLIENT, 2)]);
        assert_eq!(both.access_point().counted().copied, 1, "its place stayed");
        assert_eq!(model.buffers_free().get(), free);
    });
}
