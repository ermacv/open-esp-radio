//! An engine of both interfaces: a station and an access point of two clients over one
//! port. Whose a received frame is, the air and the buffers that both share, and what the
//! stop of one leaves of the other.

use super::receive::{addba, beacon, data, meta, qos_data, tags};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::TxEstimate;
use oer_protocols_ieee80211_testing_model::{InterfaceState, StationAccessPointModel};

/// The radio's peers: the station's access point, then the clients, then the group.
pub(super) const PEERS: usize = 4;
/// Our own access point's address, which is not the station's.
pub(super) const OWN: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
/// The network's names of the peers.
const UP: u8 = 0;
const A: u8 = 1;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const MUCH: TxEstimate = TxEstimate::Estimated(Duration::from_millis(50));

pub(super) type Layout = StationAccessPointModel<2>;

pub(super) type BothEngine<
    'r,
    'id,
    const LENT: usize = 8,
    const P: usize = MODEL_PLACES,
    const W: usize = MODEL_WINDOW,
> = EngineOfBoth<
    'r,
    'id,
    ModelPort<'id, Layout, P, Frame, TxList<PEERS>>,
    Fixed,
    PEERS,
    2,
    LENT,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    P,
    W,
>;

/// The flowing data of one interface of `$engine`.
macro_rules! flowing {
    ($engine:expr, $part:ident) => {
        $engine.$part().expect("the data flows")
    };
}

/// `$linked` of the station's access point (`up`), or of a client, acted on.
macro_rules! linked {
    ($engine:expr, up, |$linked:pat_param| $act:expr) => {{
        let mut data = flowing!($engine, station);
        let PeerPlace::Linked($linked) = data.access_point() else {
            panic!("the access point is linked");
        };
        $act
    }};
    ($engine:expr, $client:expr, |$linked:pat_param| $act:expr) => {{
        let mut data = flowing!($engine, access_point);
        let PeerPlace::Linked($linked) = data.client(Client::new($client).unwrap()) else {
            panic!("the client is linked");
        };
        $act
    }};
}

/// The interface `$side` of `$engine` stops whole, by its controller's command, whatever the other
/// does.
macro_rules! stop_one {
    ($engine:expr, $around:expr, station) => {{
        use crate::engine::{StationCommand, StationCommanded as _};
        let stop = crate::engine::tests::commanded::tickets().stop;
        $engine.command(StationCommand::Stop(stop), &mut $around.turn())
    }};
    ($engine:expr, $around:expr, access_point) => {{
        use crate::engine::{AccessPointCommanded as _, BssCommand};
        let stop = crate::engine::tests::clients_commanded::tickets().stop;
        $engine.bss(BssCommand::Stop(stop), &mut $around.turn())
    }};
}

/// Whether the stop of `$side` has ended: nothing of it is in the port or on the air.
macro_rules! has_stopped {
    ($engine:expr, $around:expr, station) => {{
        use crate::engine::{StationCommanded as _, StationEnd};
        let _ = $engine.follows(&mut $around.turn());
        matches!(
            $engine.ended(&mut $around.port),
            Some(StationEnd::Stopped(_))
        )
    }};
    ($engine:expr, $around:expr, access_point) => {{
        use crate::engine::{AccessPointCommanded as _, BssEnd};
        let _ = $engine.clients_follow(&mut $around.turn());
        matches!(
            $engine.bss_ended(&mut $around.port),
            Some(BssEnd::Stopped(..))
        )
    }};
}

pub(super) use {flowing, has_stopped, linked, stop_one};

/// Our access point's open link to `client`.
pub(super) fn own_client(client: [u8; 6]) -> ClientLink {
    let mut link = client_link(client);
    link.link.ends = DataLinkEnds::to_client(
        IndividualAddress::new(Eui48::new(client)).unwrap(),
        IndividualAddress::new(Eui48::new(OWN)).unwrap(),
        PeerQos::Qos,
    );
    link
}

pub(super) fn addresses() -> BothAddresses {
    pair(STATION, OWN)
}

fn pair(station: [u8; 6], access_point: [u8; 6]) -> BothAddresses {
    let [station, access_point] =
        [station, access_point].map(|own| IndividualAddress::new(Eui48::new(own)).unwrap());
    BothAddresses::new(station, access_point).expect("two addresses")
}

/// Both flowing, the gate open, the access point and both clients linked.
pub(super) fn both<'e, 'id, const LENT: usize, const P: usize, const W: usize>(
    run: Running<'id, Layout, P>,
    slot: &'e mut Ground<RoomOf<BothEngine<'e, 'id, LENT, P, W>>>,
) -> Bench<'e, 'id, LENT, P, W> {
    let bss = BssData {
        edca: lives(HOUR),
        ..BssData::unknown()
    };
    both_of(run, slot, bss)
}

/// The engine, what is around it, the running radio with it, and the right to stop it.
type Bench<'e, 'id, const LENT: usize, const P: usize, const W: usize> = (
    &'e mut BothEngine<'e, 'id, LENT, P, W>,
    Around<'id, Layout, P>,
    oer_protocols_ieee80211_contracts_lower_mac::StopRight<'id>,
);

/// The same, our access point's BSS `bss`.
fn both_of<'e, 'id, const LENT: usize, const P: usize, const W: usize>(
    run: Running<'id, Layout, P>,
    slot: &'e mut Ground<RoomOf<BothEngine<'e, 'id, LENT, P, W>>>,
    bss: BssData<ModelCaps>,
) -> Bench<'e, 'id, LENT, P, W> {
    let Running {
        port,
        data: rights,
        gate,
        live,
        right,
    } = run;
    let mut around = Around::new(port, live, Net::new());
    let own = (addresses(), interface(BssData::unknown()), interface(bss));
    let (room, contexts) = slot.parts();
    let engine = held(BothEngine::place(
        room,
        (
            OneShare,
            Lending {
                section: 4,
                left_free: 4,
            },
        ),
        POLICY,
        own,
        rights,
        gate,
        contexts,
    ));
    start_data(engine, &mut around);
    start_station(engine, &mut around);
    start_access_point(engine, &mut around);
    let mut data = flowing!(engine, station);
    let _ = open_gate!(data, around);
    (engine, around, right)
}

/// The data flows from rest.
pub(super) fn start_data<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut BothEngine<'_, 'id, LENT, P, W>,
    around: &mut Around<'id, Layout, P>,
) {
    let EngineData::Rested(data) = engine.data() else {
        panic!("the data rests");
    };
    let _ = data.flows(around.live());
}

/// The station's access point is linked.
pub(super) fn start_station<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut BothEngine<'_, 'id, LENT, P, W>,
    around: &mut Around<'id, Layout, P>,
) {
    let mut station = flowing!(engine, station);
    rule_is!(station, station, InterfaceProtection::Open, around);
    let PeerPlace::Free(free) = station.access_point() else {
        panic!("the access point is free");
    };
    let link = station_link(2, HOUR);
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
}

/// Our access point's clients are linked, both.
pub(super) fn start_access_point<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut BothEngine<'_, 'id, LENT, P, W>,
    around: &mut Around<'id, Layout, P>,
) {
    let mut ap = flowing!(engine, access_point);
    rule_is!(ap, access_point, InterfaceProtection::Open, around);
    for (client, address) in [(0, CLIENT_A), (1, CLIENT_B)] {
        let PeerPlace::Free(free) = ap.client(Client::new(client).unwrap()) else {
            panic!("the client is free");
        };
        let _ = free.link(own_client(address), Carrying::Carrying, &mut around.turn());
    }
}

/// Run `act` over both interfaces.
pub(super) fn on_both(
    act: impl for<'e, 'id> FnOnce(&'e mut BothEngine<'e, 'id>, Around<'id, Layout>),
) {
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let (engine, around, _) = both(run, &mut slot);
        act(engine, around);
    });
}

/// `frame` of the tests' station, from `client` to our own access point.
pub(super) fn to_own(client: [u8; 6], mut frame: Vec<u8>) -> Vec<u8> {
    if frame[0] & 0x0c == 0x08 {
        // To DS: Address 3 is the destination.
        frame[1] = 0x01;
        frame[16..22].copy_from_slice(&DESTINATION);
    }
    frame[4..10].copy_from_slice(&OWN);
    frame[10..16].copy_from_slice(&client);
    frame
}

/// Best effort's chain ends as `air` says, and what goes after it is held on the air.
pub(super) fn ends<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut BothEngine<'_, 'id, LENT, P, W>,
    around: &mut Around<'id, Layout, P>,
    air: Air,
) {
    around.port.set_air(BEST_EFFORT, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(BEST_EFFORT, Air::Hold);
}

/// The network offers the MSDUs `ids` of best effort to `destination`.
pub(super) fn offer<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
    destination: [u8; 6],
    ids: core::ops::Range<u32>,
) {
    for id in ids {
        around.net.offer(id, UP0, destination);
    }
    let _ = engine.offered(&mut around.turn());
}

/// The MSDU at the head of each publication, by name.
pub(super) fn went<const P: usize>(around: &Around<'_, Layout, P>) -> Vec<u32> {
    let published = around.port.published().iter();
    published
        .filter_map(|went| named(&went.frames[0]))
        .collect()
}

/// The two own addresses are two.
#[test]
fn one_address_is_not_two_interfaces() {
    assert_eq!(
        BothAddresses::new(station_address(), station_address()),
        None
    );
}

/// Whose a frame is, by its direction, its address and its kind; and whose controller hears
/// of it.
#[test]
fn a_received_frame_is_its_own_interfaces() {
    let to = |receiver: [u8; 6], mut frame: Vec<u8>| {
        frame[4..10].copy_from_slice(&receiver);
        frame
    };
    // A frame of `kind` from `transmitter`, of the BSS `bssid`.
    let of = |kind: u8, transmitter: [u8; 6], bssid: [u8; 6]| {
        let mut frame = beacon(1);
        frame[0] = kind;
        frame[10..16].copy_from_slice(&transmitter);
        frame[16..22].copy_from_slice(&bssid);
        frame
    };
    const PROBE_REQUEST: u8 = 0x40;
    const PROBE_RESPONSE: u8 = 0x50;
    const BEACON: u8 = 0x80;
    const ACTION: u8 = 0xd0;
    const GROUP: [u8; 6] = [0xff; 6];
    const SOMEBODY: [u8; 6] = [2, 0, 0, 0, 0, 0x55];
    const OTHER_BSS: [u8; 6] = [2, 0, 0, 0, 0, 0x77];
    let probe = || of(PROBE_REQUEST, SOMEBODY, GROUP);
    let station = |peer| (peer, VifRole::Station);
    let ap = |peer| (peer, VifRole::AccessPoint);
    // Each frame, and whose it is: delivered as its tag, or told.
    let table: [(Vec<u8>, Whither); 28] = [
        (data(1, receive::IPV4, 1), Whither::Network),
        (to([0xff; 6], data(2, receive::IPV4, 2)), Whither::Network),
        (
            to_own(CLIENT_A, data(1, receive::IPV4, 3)),
            Whither::Network,
        ),
        // To our access point's address, but from the DS; to the station's, but to the DS; to
        // a group, but to the DS; and between two access points.
        (to(OWN, data(3, receive::IPV4, 4)), Whither::Nobody),
        (
            to(STATION, to_own(CLIENT_A, data(2, receive::IPV4, 5))),
            Whither::Nobody,
        ),
        (
            to([0xff; 6], to_own(CLIENT_A, data(3, receive::IPV4, 6))),
            Whither::Nobody,
        ),
        (
            {
                let mut frame = data(4, receive::IPV4, 7);
                frame[1] = 0x03;
                frame
            },
            Whither::Nobody,
        ),
        // Management: by its address, and to a group by what it asks.
        (to([0xff; 6], beacon(1)), Whither::Told(station(Some(UP)))),
        // Who looks for a network is the engine's own to answer.
        (to([0xff; 6], probe()), Whither::Back),
        (to(STATION, beacon(2)), Whither::Told(station(Some(UP)))),
        (to(OWN, probe()), Whither::Back),
        (to_own(CLIENT_A, beacon(3)), Whither::Told(ap(Some(A)))),
        // A Probe Request to a group asks the BSS it names, or every one.
        (of(PROBE_REQUEST, SOMEBODY, OWN), Whither::Back),
        (
            of(PROBE_REQUEST, SOMEBODY, ACCESS_POINT_ADDRESS),
            Whither::Nobody,
        ),
        // Any other one to a group is of the BSS it names; a Beacon speaks to stations.
        (of(ACTION, CLIENT_A, OWN), Whither::Told(ap(None))),
        (
            of(ACTION, ACCESS_POINT_ADDRESS, ACCESS_POINT_ADDRESS),
            Whither::Told(station(Some(UP))),
        ),
        (
            of(BEACON, OTHER_BSS, OTHER_BSS),
            Whither::Told(station(None)),
        ),
        // What a station overhears: who scans takes the answers to others too.
        (
            to(SOMEBODY, of(PROBE_RESPONSE, OTHER_BSS, OTHER_BSS)),
            Whither::Told(station(None)),
        ),
        (
            of(PROBE_RESPONSE, OTHER_BSS, OTHER_BSS),
            Whither::Told(station(None)),
        ),
        // What says that we sent it, whatever it is.
        (of(BEACON, OWN, OWN), Whither::Nobody),
        (of(PROBE_REQUEST, STATION, GROUP), Whither::Nobody),
        (to_own(STATION, data(5, receive::IPV4, 8)), Whither::Nobody),
        (
            {
                let mut frame = data(6, receive::IPV4, 9);
                frame[10..16].copy_from_slice(&OWN);
                frame
            },
            Whither::Nobody,
        ),
        // Control: by the receiver's address. A poll of no client's is told as a stranger's.
        (receive::ps_poll(1, STATION, CLIENT_A), Whither::Back),
        (receive::ps_poll(1, SOMEBODY, CLIENT_A), Whither::Nobody),
        (receive::ps_poll(1, OWN, STATION), Whither::Nobody),
        (receive::ps_poll(1, OWN, CLIENT_A), Whither::Polls),
        (to(SOMEBODY, receive::bar(3)), Whither::Nobody),
    ];
    for (index, (frame, whither)) in table.into_iter().enumerate() {
        on_both(|engine, mut around| {
            let tag = *frame.last().unwrap();
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
            let refusals = flowing!(engine, station).refusals();
            let got = (tags(&around), around.told.of.clone(), refusals.foreign);
            let expected = match whither {
                Whither::Back | Whither::Polls => (std::vec![], std::vec![], 0),
                Whither::Network => (std::vec![tag], std::vec![], 0),
                Whither::Told(of) => (std::vec![], std::vec![of], 0),
                Whither::Nobody => (std::vec![], std::vec![], 1),
            };
            assert_eq!(got, expected, "row {index}");
        });
    }
}

/// Where a received frame goes.
#[derive(Clone, Copy, Debug)]
enum Whither {
    Network,
    Told((Option<u8>, VifRole)),
    /// It is the interface's, which has no use for it.
    Back,
    /// Told as a client's poll.
    Polls,
    Nobody,
}

/// One device is our access point and our client: it is two peers, by the direction of its
/// frames, each with its own agreement and its own last frame.
#[test]
fn one_device_may_be_our_access_point_and_our_client() {
    on_both(|engine, mut around| {
        linked!(engine, 0, |client| {
            let _ = client.unlink(&mut around.turn());
        });
        {
            let mut data = flowing!(engine, access_point);
            let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
                panic!("the place is free");
            };
            let link = own_client(ACCESS_POINT_ADDRESS);
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        around.port.land(&addba(0), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(ACCESS_POINT_ADDRESS, Own::Response(0))],
            "the station's agreement"
        );
        // The same number twice, a hole before the station's: the client's goes at once.
        around.port.land(&qos_data(1, 1), meta());
        around
            .port
            .land(&to_own(ACCESS_POINT_ADDRESS, qos_data(1, 2)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2]);
        around.port.land(&qos_data(0, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 3, 1]);
    });
}

/// The station had the air alone and is empty for a moment, and a client begins in it. The
/// station comes back and has every other chain; and so the other way.
#[test]
fn an_interface_that_was_empty_for_a_moment_shares_the_air_with_the_other() {
    for (first, second, peer) in [
        (ACCESS_POINT_ADDRESS, CLIENT_A, UP),
        (CLIENT_A, ACCESS_POINT_ADDRESS, A),
    ] {
        on_both(|engine, mut around| {
            offer(engine, &mut around, first, 1..2);
            engine
                .queues
                .charge(QueueId::new(Peer::new(peer).unwrap(), UP0), MUCH);
            ends(engine, &mut around, Air::Ack);
            offer(engine, &mut around, second, 100..140);
            offer(engine, &mut around, first, 2..42);
            for _ in 0..20 {
                ends(engine, &mut around, Air::Ack);
            }
            let went = &went(&around)[1..];
            let of_first = went.iter().filter(|id| **id < 100).count();
            assert!((9..=11).contains(&of_first), "{went:?}");
        });
    }
}

/// A client sleeps with data waiting while the station goes on. Woken, it does not silence
/// the station for all the air that had meanwhile.
#[test]
fn a_client_that_slept_does_not_silence_the_station() {
    on_both(|engine, mut around| {
        linked!(engine, 0, |mut client| {
            let _ = client.hold(&mut around.turn());
        });
        offer(engine, &mut around, CLIENT_A, 100..140);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..41);
        engine
            .queues
            .charge(QueueId::new(Peer::new(UP).unwrap(), UP0), MUCH);
        ends(engine, &mut around, Air::Ack);
        let before = around.port.published().len();
        linked!(engine, 0, |mut client| {
            let _ = client.release(&mut around.turn());
        });
        for _ in 0..20 {
            ends(engine, &mut around, Air::Ack);
        }
        let went = &went(&around)[before..];
        let of_up = went.iter().filter(|id| **id < 100).count();
        assert!((9..=12).contains(&of_up), "{went:?}");
    });
}

/// The buffers are the radio's: a sleeping client's frames fill the port, and give way to
/// the station's, the oldest first.
#[test]
fn a_sleeping_clients_frames_give_their_buffers_to_the_station() {
    on_both(|engine, mut around| {
        // Its frames stay in the port, each laid while it was awake: an aggregate a turn.
        linked!(engine, 0, |mut client| {
            let NamePlace::Unnamed(unnamed) = client.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
            let NamePlace::Named(named) = client.naming() else {
                panic!("nothing of the TID is laid");
            };
            let _ = named.tx_agreement(granted(64), &mut around.turn());
        });
        // A chain of another client holds the queue, so that its frames are laid and stay.
        offer(engine, &mut around, CLIENT_B, 90..91);
        offer(
            engine,
            &mut around,
            CLIENT_A,
            100..100 + DATA_BUFFERS_OF_BOTH as u32,
        );
        while engine.round(&mut around.turn()) == Rest::Round {}
        let free = |around: &Around<'_, Layout>| around.port.buffers_free().get();
        assert_eq!(
            laid(&around).len(),
            DATA_BUFFERS_OF_BOTH,
            "every buffer is laid"
        );
        assert_eq!(
            free(&around),
            MODEL_TX_BUFFERS - DATA_BUFFERS_OF_BOTH,
            "both interfaces' frames are counted"
        );
        linked!(engine, 0, |mut client| {
            let _ = client.hold(&mut around.turn());
        });
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::HeldTooLong)]);
        assert!(!laid(&around).contains(&100), "its oldest went");
        ends(engine, &mut around, Air::Ack);
        assert_eq!(went(&around), [90, 1]);
    });
}

/// One interface's data stops with a chain on the air, a frame laid, an MSDU at the network
/// and received units that wait: all of it goes, and nothing of the other's moves. The chain
/// ends by itself, and the other's goes after it.
#[test]
fn the_stop_of_one_interfaces_data_leaves_the_others() {
    for station_stops in [true, false] {
        on_both(|engine, mut around| {
            let (stopping, staying) = if station_stops {
                (ACCESS_POINT_ADDRESS, CLIENT_A)
            } else {
                (CLIENT_A, ACCESS_POINT_ADDRESS)
            };
            offer(engine, &mut around, stopping, 1..4);
            offer(engine, &mut around, staying, 100..103);
            assert_eq!(went(&around), [1], "its chain is on the air");
            // The network has no room: a unit of each waits, the stopping one's first and last.
            (around.net.lend_limit, around.net.copy_room) = (0, 0);
            let received = |of_station: bool, number, tag| {
                let frame = data(number, receive::IPV4, tag);
                if of_station {
                    frame
                } else {
                    to_own(CLIENT_A, frame)
                }
            };
            for (of_stopping, number, tag) in [(true, 1, 11), (false, 1, 12), (true, 2, 13)] {
                let frame = received(of_stopping == station_stops, number, tag);
                around.port.land(&frame, meta());
            }
            let _ = engine.received(&mut around.turn());
            assert_eq!(engine.rx_held(), (3, 0));

            if station_stops {
                let _ = stop_one!(engine, around, station);
            } else {
                let _ = stop_one!(engine, around, access_point);
            }
            assert_eq!(engine.rx_held(), (1, 0), "the other's unit waits on");
            let laid_now = laid(&around);
            assert!(
                laid_now.iter().all(|id| *id == 1 || *id >= 100),
                "{laid_now:?}"
            );
            assert_eq!(around.net.home(), [1, 2, 3, 100], "what waited ended");
            let refused = |engine: &BothEngine<'_, '_>| {
                let refusals = engine.rx_refusals();
                (refusals.link_held, refusals.foreign)
            };
            let ended = refused(engine);
            assert_eq!(
                ended,
                (2, 0),
                "what waited of the link that ended is counted"
            );

            // The room comes, and the stopped one's frames find nobody.
            around.net.copy_room = 4;
            around.port.land(&received(station_stops, 3, 14), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(tags(&around), [12]);
            assert_eq!(refused(engine), ended);

            let before = lessons(engine);
            ends(engine, &mut around, Air::Ack);
            assert_eq!(lessons(engine), before, "an ended link's teaches nothing");
            for _ in 0..3 {
                ends(engine, &mut around, Air::Ack);
            }
            assert_eq!(went(&around), [1, 100, 101, 102]);
            assert!(laid(&around).is_empty());
        });
    }
}

/// The station stops with its chain on the air: its key leaves once the chain has ended, and its
/// stop ends behind that. The access point's data goes on meanwhile.
#[test]
fn a_stopping_interfaces_key_leaves_behind_its_chain_beside_the_others_data() {
    on_both(|engine, mut around| {
        linked!(engine, up, |peer| {
            let _ = peer.unlink(&mut around.turn());
        });
        {
            let mut data = flowing!(engine, station);
            rule_is!(data, station, CCMP, around);
            let PeerPlace::Free(free) = data.access_point() else {
                panic!("the access point is free");
            };
            let mut link = station_link(2, HOUR);
            link.link.data.ends = DataLinkEnds::to_access_point(
                OwnAddress::new(station_address()),
                Bssid::new(access_point_address()).unwrap(),
                PeerQos::Qos,
            );
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        linked!(engine, up, |mut peer| {
            let KeyPlace::Empty(empty) = peer.key() else {
                panic!("no key is installed");
            };
            let _ = empty.install(new_key(1), &mut around.turn());
        });
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        let _ = stop_one!(engine, around, station);
        assert_eq!(key_ends(&around), [KeyWritten::Installed], "it waits");
        assert!(!has_stopped!(engine, around, station));
        offer(engine, &mut around, CLIENT_A, 100..101);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(
            key_ends(&around),
            [KeyWritten::Installed, KeyWritten::Removed]
        );
        assert!(has_stopped!(engine, around, station));
        assert_eq!(went(&around), [1, 100]);
    });
}

/// The access point's budget ran out with more to lay, and the station's data stops. The
/// answer of the stop is the other's too: it goes on in that turn.
#[test]
fn the_stop_of_one_interface_answers_for_the_other() {
    on_both(|engine, mut around| {
        linked!(engine, 0, |mut client| {
            let NamePlace::Unnamed(unnamed) = client.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(UP0, &mut around.turn()).unwrap();
            let NamePlace::Named(named) = client.naming() else {
                panic!("nothing of the TID is laid");
            };
            let _ = named.tx_agreement(granted(64), &mut around.turn());
        });
        for id in 100..110 {
            around.net.offer(id, UP0, CLIENT_A);
        }
        assert_eq!(engine.offered(&mut around.turn()), Rest::Round);
        let before = laid(&around).len();
        let _ = stop_one!(engine, around, station);
        assert!(laid(&around).len() > before, "it is asked for its next");
    });
}

/// Each interface has a network of its own, which is told whose each frame is: two broadcasts
/// do not say it. The station's network takes nothing, and its unit waits; a client's goes.
#[test]
fn a_frame_goes_to_the_network_of_its_interface() {
    on_both(|engine, mut around| {
        around.net.lend_limit = 0;
        let all = |mut frame: Vec<u8>, at: usize| {
            frame[at..at + 6].copy_from_slice(&[0xff; 6]);
            frame
        };
        let down = |number, tag| all(data(number, receive::IPV4, tag), 4);
        let up = |number, tag| all(to_own(CLIENT_A, data(number, receive::IPV4, tag)), 16);
        around.port.land(&down(1, 1), meta());
        around.port.land(&up(1, 2), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            (tags(&around), &*around.net.from),
            (std::vec![1, 2], &[UP, A][..])
        );

        around.net.shut.push(UP);
        around.port.land(&down(2, 3), meta());
        around.port.land(&up(2, 4), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 4]);
        assert_eq!(engine.rx_held(), (1, 0));
        around.net.shut.clear();
        let _ = engine.returned(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 4, 3]);
        assert_eq!(around.net.from, [UP, A, A, UP]);
    });
}

/// The station's network stands, and one unit waits for it. What a client sends goes to the access point's in the
/// round that finds it.
#[test]
fn a_unit_that_waits_for_one_network_does_not_stop_the_others() {
    on_both(|engine, mut around| {
        (around.net.lend_limit, around.net.copy_room) = (0, 16);
        around.net.shut.push(UP);
        around.port.land(&data(1, receive::IPV4, 1), meta());
        let _ = engine.received(&mut around.turn());
        for number in 2..12 {
            let frame = to_own(CLIENT_A, data(number, receive::IPV4, number as u8));
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(engine.reading(), Reading::Reads);
            assert_eq!(tags(&around).last(), Some(&(number as u8)));
        }
        assert_eq!(engine.rx_held(), (1, 0));
    });
}

/// The station's data stops over a hole of its reorder. Its agreement orders nothing any more:
/// the hole that gives way for the last place is the access point's, and the ring is read.
#[test]
fn a_stopped_interfaces_hole_gives_way_for_nobody() {
    on_both(|engine, mut around| {
        (around.net.lend_limit, around.net.copy_room) = (0, 16);
        around.port.land(&addba(0), meta());
        around.port.land(&to_own(CLIENT_A, addba(0)), meta());
        around.port.land(&to_own(CLIENT_B, addba(0)), meta());
        let _ = engine.received(&mut around.turn());
        around.port.land(&qos_data(1, 1), meta());
        let _ = engine.received(&mut around.turn());
        let _ = stop_one!(engine, around, station);
        assert_eq!(engine.rx_held(), (0, 0));
        for number in 1..=6 {
            let frame = to_own(CLIENT_A, qos_data(number, 100 + number as u8));
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
        }
        for number in 1..=2 {
            let frame = to_own(CLIENT_B, qos_data(number, 200 + number as u8));
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
        }
        assert_eq!(
            tags(&around),
            [101, 102, 103, 104, 105, 106],
            "A's gave way"
        );
        around.port.land(&to_own(CLIENT_A, beacon(9)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            around.told.of,
            [(Some(A), VifRole::AccessPoint)],
            "the ring is read"
        );
    });
}

/// The inactivity timeout of a stopped interface's agreement runs out while the other's data
/// flows: nothing is written and nobody is told, and the pump is not woken for it.
#[test]
fn a_stopped_interfaces_agreement_does_not_run_out() {
    for station_stops in [true, false] {
        on_both(|engine, mut around| {
            // One time unit.
            let mut request = addba(0);
            request[29..31].copy_from_slice(&1_u16.to_le_bytes());
            let request = if station_stops {
                request
            } else {
                to_own(CLIENT_A, request)
            };
            around.port.land(&request, meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(own_frames!(engine, around).len(), 1);
            assert!(engine.deadline().is_some(), "it has a deadline");
            let rest = if station_stops {
                stop_one!(engine, around, station)
            } else {
                stop_one!(engine, around, access_point)
            };
            assert_eq!(rest, Rest::Event);
            assert_eq!(engine.deadline(), None);
            let writes = around.port.record().len();
            around.pass(1_100);
            assert_eq!(engine.due(&mut around.turn()), Rest::Event);
            assert_eq!(around.port.record().len(), writes);
            assert!(own_frames!(engine, around).is_empty());
        });
    }
}

/// The network raises what waits for a client whose link has ended, and another link begins in its place. Nothing of the
/// first's is asked for: no buffer is lent before something is raised for the new one.
#[test]
fn what_was_raised_without_a_link_is_dropped() {
    on_both(|engine, mut around| {
        linked!(engine, 0, |client| {
            let _ = client.unlink(&mut around.turn());
        });
        around.net.pace = Pace::Later;
        around.net.raised.push((A, UP0));
        let _ = engine.offered(&mut around.turn());
        assert!(
            engine
                .queues
                .waits()
                .has(QueueId::new(Peer::new(A).unwrap(), UP0))
        );
        {
            let mut data = flowing!(engine, access_point);
            let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
                panic!("the place is free");
            };
            let _ = free.link(own_client(CLIENT_A), Carrying::Carrying, &mut around.turn());
        }
        assert!(engine.queues.waits().is_empty());
        assert!(around.net.held.is_empty());
    });
}

/// A client's hole is open and nothing else waits: the pump is woken as its time is over, and
/// what stood behind it goes.
#[test]
fn a_clients_hole_wakes_the_pump() {
    on_both(|engine, mut around| {
        around.port.land(&to_own(CLIENT_A, addba(0)), meta());
        let _ = engine.received(&mut around.turn());
        around
            .port
            .land(&to_own(CLIENT_A, qos_data(1, 101)), meta());
        let _ = engine.received(&mut around.turn());
        let at = engine.deadline().expect("the hole has a time");
        assert!(tags(&around).is_empty());
        around.micros = at.as_micros();
        let _ = engine.due(&mut around.turn());
        assert_eq!(tags(&around), [101]);
    });
}

/// A BlockAckReq to our access point moves its client's window, and one to the station the
/// station's.
#[test]
fn a_block_ack_request_is_its_receivers() {
    on_both(|engine, mut around| {
        around.port.land(&addba(0), meta());
        around.port.land(&to_own(CLIENT_A, addba(0)), meta());
        around.port.land(&qos_data(1, 1), meta());
        around
            .port
            .land(&to_own(CLIENT_A, qos_data(1, 101)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(engine.rx_held(), (0, 2));
        let mut request = receive::bar(1);
        request[4..10].copy_from_slice(&OWN);
        request[10..16].copy_from_slice(&CLIENT_A);
        around.port.land(&request, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [101]);
        around.port.land(&receive::bar(1), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [101, 1]);
    });
}

/// Each interface's chains contend by its own set and settle by it: the AIFSN, the window,
/// which a miss of the other's leaves, and the lifetime of its MSDUs.
#[test]
fn each_interface_contends_and_settles_by_its_own_set() {
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let own_set = BssData {
            edca: crate::plane::tests::best_effort_set(5, 5, 10),
            ..BssData::unknown()
        };
        let (engine, mut around, ..) = both_of(run, &mut slot, own_set);
        super::lists::transmissions(engine, 8);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        offer(engine, &mut around, CLIENT_A, 101..102);
        // The station's misses, and goes again after the client's.
        ends(engine, &mut around, Air::NoAck);
        ends(engine, &mut around, Air::Ack);
        ends(engine, &mut around, Air::Ack);
        let published = around.port.published().iter();
        let contended: Vec<_> = published
            .map(|went| (went.aifsn.get(), went.backoff.get()))
            .collect();
        assert_eq!(went(&around), [1, 101, 1]);
        assert_eq!(contended, [(3, 15), (5, 31), (3, 31)]);
    });
    // A chain that never reached the air keeps its frame until the lifetime of its own
    // interface's set: the access point's is a millisecond, the station's an hour.
    for (to, id, stays) in [(ACCESS_POINT_ADDRESS, 1, true), (CLIENT_A, 101, false)] {
        running::<Layout, _>(|run| {
            let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
            let brief = BssData {
                edca: lives(Duration::from_millis(1)),
                ..BssData::unknown()
            };
            let (engine, mut around, ..) = both_of(run, &mut slot, brief);
            offer(engine, &mut around, to, id..id + 1);
            around.pass(2_000);
            ends(engine, &mut around, Air::Deny);
            assert_eq!(!laid(&around).is_empty(), stays, "{id}");
        });
    }
}

/// The share of the banks is an interface's: with one a client the station has as many as its
/// own share says.
#[test]
fn an_interfaces_peers_share_its_own_banks() {
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let Running {
            port,
            data: rights,
            gate,
            live,
            ..
        } = run;
        let mut around = Around::new(port, live, Net::new());
        let bss = BssData::unknown();
        let own = (
            addresses(),
            interface(bss),
            InterfacePolicy {
                bss,
                rts: RtsThreshold::Off,
                agreements: BankShare::new(1),
                rates: (),
            },
        );
        let (room, contexts) = slot.parts();
        let engine = held(BothEngine::place(
            room,
            (
                OneShare,
                Lending {
                    section: 4,
                    left_free: 4,
                },
            ),
            POLICY,
            own,
            rights,
            gate,
            contexts,
        ));
        start_data(engine, &mut around);
        start_station(engine, &mut around);
        start_access_point(engine, &mut around);
        for tid in [0, 5] {
            // The parameter set's TID.
            let mut request = addba(0);
            request[27] |= tid << 2;
            around.port.land(&request, meta());
            around.port.land(&to_own(CLIENT_A, request), meta());
            let _ = engine.received(&mut around.turn());
        }
        let state = around.port.state();
        let running = |of: &InterfaceState| of.agreements.map(|held| held.is_some());
        assert_eq!(running(&state.station), [true, true, false, false]);
        assert_eq!(running(&state.access_point), [true, false, false, false]);
    });
}

/// The data stops with a chain on the air, the radio running yet. The port's facts are taken all
/// the same: the chain settles, and what lands goes back.
#[test]
fn the_ports_facts_are_taken_while_no_data_flows() {
    use oer_protocols_ieee80211_contracts_lower_mac::PortWake;
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let Running {
            port,
            data: rights,
            gate,
            live,
            ..
        } = run;
        let mut around = Around::new(port, live, Net::new());
        let bss = BssData::unknown();
        let own = (addresses(), interface(bss), interface(bss));
        let (room, contexts) = slot.parts();
        let engine = held(BothEngine::place(
            room,
            (
                OneShare,
                Lending {
                    section: 4,
                    left_free: 4,
                },
            ),
            POLICY,
            own,
            rights,
            gate,
            contexts,
        ));
        start_data(engine, &mut around);
        start_station(engine, &mut around);
        {
            let mut data = flowing!(engine, station);
            let _ = open_gate!(data, around);
        }
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..2);
        let _ = stop_data!(engine, &mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        around.port.land(&beacon(1), meta());
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        assert!(
            around
                .port
                .poll_facts(&mut cx, Instant::from_micros(0))
                .tx
                .is_raised()
        );
        let _ = engine.transmitted(&mut around.turn());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.chains_on(BEST_EFFORT), 0);
        assert_eq!((around.port.ring_len(), around.port.places_held()), (0, 0));
        assert!(around.told.frames.is_empty());
        assert!(
            around
                .port
                .poll_facts(&mut cx, Instant::from_micros(0))
                .is_empty(),
            "none stays raised"
        );
    });
}

/// An access point alone hears no Beacon: it speaks to stations, and the machine reads none.
/// A station alone hears what is for others while it scans.
#[test]
fn an_interface_alone_hears_what_is_its_own() {
    let mut overheard = beacon(1);
    overheard[0] = 0x50;
    overheard[4..10].copy_from_slice(&CLIENT_B);
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.port.land(&beacon(1), meta());
        around.port.land(&overheard, meta());
        let _ = engine.received(&mut around.turn());
        assert!(around.told.frames.is_empty());
        assert_eq!(engine.rx_refusals().foreign, 2);
    });
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.land(&overheard, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.of, [(None, VifRole::Station)]);
    });
}

/// The data stopped, then the radio: both interfaces rest, and both
/// flow in the next run as in the first, at the two addresses given between the runs.
#[test]
fn both_rest_at_the_radios_stop_and_flow_again() {
    const NEW_STATION: [u8; 6] = [2, 0, 0, 0, 0, 0x31];
    const NEW_OWN: [u8; 6] = [2, 0, 0, 0, 0, 0x39];
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let (engine, mut around, mut right) = both(run, &mut slot);
        offer(engine, &mut around, CLIENT_A, 1..3);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 3..4);
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(around.net.answers.len(), 0);
        let _ = engine.round(&mut around.turn());
        let mut seen = Seen::default();
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, &mut seen);
                engine.addresses(stopped, pair(NEW_STATION, NEW_OWN));
            },
        );
        assert_eq!(
            seen.0,
            [Event::Lost(DataLoss::Indeterminate)],
            "the chain out"
        );
        assert!(laid(&around).is_empty());
        around.live = Some(live);
        start_data(engine, &mut around);
        start_station(engine, &mut around);
        start_access_point(engine, &mut around);
        {
            let mut data = flowing!(engine, access_point);
            let _ = open_gate!(data, around);
        }
        let before = around.port.published().len();
        offer(engine, &mut around, CLIENT_A, 5..6);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 6..7);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(went(&around)[before..], [5, 6]);
        // Each at its new address, and at the old one no more.
        let to = |receiver: [u8; 6], mut frame: Vec<u8>| {
            frame[4..10].copy_from_slice(&receiver);
            frame
        };
        for (receiver, tag) in [(STATION, 1), (NEW_STATION, 2)] {
            let frame = to(receiver, data(1, receive::IPV4, tag));
            around.port.land(&frame, meta());
        }
        for (receiver, tag) in [(OWN, 3), (NEW_OWN, 4)] {
            let frame = to(receiver, to_own(CLIENT_A, data(1, receive::IPV4, tag)));
            around.port.land(&frame, meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 4]);
    });
}

/// Both interfaces' reorders together retain no more than one window, though places are free: past that the oldest hole
/// gives way, whichever interface's it is.
#[test]
fn both_interfaces_together_retain_one_window() {
    for station_first in [true, false] {
        crate::model::running_on::<Layout, 8, _>(|run| {
            let mut slot = Ground::<RoomOf<BothEngine<'_, '_, 8, 8, 3>>>::new();
            let (engine, mut around, _) = both(run, &mut slot);
            around.port.land(&addba(0), meta());
            around.port.land(&to_own(CLIENT_A, addba(0)), meta());
            let _ = engine.received(&mut around.turn());
            around.told.unread();
            let mut land = |of_station: bool, number: u16| {
                let tag = number as u8 + if of_station { 0 } else { 100 };
                let frame = qos_data(number, tag);
                let frame = if of_station {
                    frame
                } else {
                    to_own(CLIENT_A, frame)
                };
                around.port.land(&frame, meta());
                let _ = engine.received(&mut around.turn());
                (tags(&around), engine.rx_held())
            };
            // Number 0 of each is lost.
            assert_eq!(land(station_first, 1), (vec![], (0, 1)));
            assert_eq!(land(station_first, 2), (vec![], (0, 2)));
            assert_eq!(land(!station_first, 1), (vec![], (0, 3)));
            let first = if station_first { [1, 2] } else { [101, 102] };
            assert_eq!(land(!station_first, 2), (first.to_vec(), (0, 2)));
        });
    }
}

/// Both interfaces' reorders retain in the port's one set of places. The frame that takes the
/// last one makes the oldest hole give way, whichever interface's it is.
#[test]
fn the_oldest_hole_of_both_interfaces_gives_way() {
    for station_first in [true, false] {
        on_both(|engine, mut around| {
            around.net.lend_limit = 0;
            around.net.copy_room = 8;
            around.port.land(&addba(0), meta());
            around.port.land(&to_own(CLIENT_A, addba(0)), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(
                named_own(&own_frames!(engine, around)),
                [
                    (ACCESS_POINT_ADDRESS, Own::Response(0)),
                    (CLIENT_A, Own::Response(0))
                ]
            );
            let frame = |of_station: bool, number: u16| {
                let tag = number as u8 + if of_station { 0 } else { 100 };
                let frame = qos_data(number, tag);
                if of_station {
                    frame
                } else {
                    to_own(CLIENT_A, frame)
                }
            };
            // Number 0 of each is lost: behind it wait 1 and 2, then the other's. The model
            // has eight places.
            let mut landed = Vec::new();
            around.told.unread();
            for number in 1..=2 {
                landed.push((station_first, number));
            }
            for number in 1..=5 {
                landed.push((!station_first, number));
            }
            for (of_station, number) in &landed {
                around.port.land(&frame(*of_station, *number), meta());
                let _ = engine.received(&mut around.turn());
            }
            assert_eq!(engine.rx_held(), (0, 7), "one place is free");
            assert!(tags(&around).is_empty());
            // One more of the second takes it: the first's hole is the oldest.
            around.port.land(&frame(!station_first, 6), meta());
            let _ = engine.received(&mut around.turn());
            let expected = if station_first { [1, 2] } else { [101, 102] };
            assert_eq!(tags(&around), expected);
            assert_eq!(engine.rx_held(), (0, 6));
        });
    }
}

/// A peer's name over the radio leads to its interface and its name there, and the view of
/// it gives the first back.
#[test]
fn the_radios_name_leads_to_the_interfaces_and_back() {
    on_both(|engine, _around| {
        for peer in Peer::<PEERS>::every() {
            let back = match BothEngine::<'_, '_, 8, MODEL_PLACES, MODEL_WINDOW>::whose(peer) {
                Whose::Station(_) => linked!(engine, up, |linked| linked.peer()),
                Whose::AccessPoint(Member::Group) => names::group(),
                Whose::AccessPoint(Member::Client(client)) => {
                    let mut data = flowing!(engine, access_point);
                    let PeerPlace::Linked(linked) = data.client(client) else {
                        panic!("the client is linked");
                    };
                    linked.peer()
                }
            };
            assert_eq!(back, peer);
        }
    });
}

/// The host sizes of the engine with one interface and with both, of as many clients: a
/// figure for the report. A second interface adds its part and nothing else of the radio's
/// but its peer's queues.
#[test]
fn the_sizes_of_an_engine_of_one_interface_and_of_both() {
    use core::mem::size_of;
    type StationAlone = StationEngine<'static, 'static, 8>;
    type ApAlone = ApEngine<'static, 'static, 2, 3, 8>;
    let (station, ap) = (
        size_of::<StationPart<'static, 'static>>(),
        size_of::<ApPart<'static, 'static, 2, 3>>(),
    );
    let queues = size_of::<TxQueues<4>>() - size_of::<TxQueues<3>>();
    std::println!(
        "engine: station {} (its part {station}), access point of two {} (its part {ap}), \
         both {} (a peer's queues {queues})",
        size_of::<StationAlone>(),
        size_of::<ApAlone>(),
        size_of::<BothEngine<'static, 'static>>(),
    );
    let lane = size_of::<StationLane<(), ModelBlock, ModelCaps>>();
    assert!(
        size_of::<BothEngine<'static, 'static>>() <= size_of::<ApAlone>() + station + lane + queues
    );
}

/// The group of our access point linked, open, its frames at 6 Mb/s, and client A asleep.
pub(super) fn group_before_a_sleeper<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
) {
    let link = NewGroupLink {
        access_point: IndividualAddress::new(Eui48::new(OWN)).unwrap(),
        rate: LegacyRate::Ofdm6M,
    };
    {
        let mut data = flowing!(engine, access_point);
        let GroupPlaceNow::Free(free) = data.group::<MODEL_GROUPS>() else {
            panic!("the group has no link");
        };
        let _ = free.link(link, &mut around.turn());
    }
    let mut asleep = super::receive::uplink(0x1148, CLIENT_A);
    asleep[4..10].copy_from_slice(&OWN);
    around.port.land(&asleep, meta());
    let _ = engine.received(&mut around.turn());
}

/// A DTIM beacon that announced the group went.
pub(super) fn beacon_went<'id>(engine: &mut BothEngine<'_, 'id>, around: &mut Around<'id, Layout>) {
    let now = Instant::from_micros(around.micros);
    let queue = QueueId::new(names::group(), GROUP_TID);
    engine
        .parts
        .2
        .open(queue, &around.port, super::group::window(8), now);
    let _ = engine.intake(&mut around.turn());
}

pub(super) const TO_ALL: [u8; 6] = [0xff; 6];

/// Every MSDU of `ids` of `priority` is offered.
pub(super) fn offer_of<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
    (to, priority): ([u8; 6], WmmUserPriority),
    ids: core::ops::Range<u32>,
) {
    for id in ids {
        around.net.offer(id, priority, to);
    }
    let _ = engine.offered(&mut around.turn());
}

/// A client's voice waits behind the group's window. It bars nobody there: the station's voice
/// goes, chain after chain, though the client had the less air.
#[test]
fn a_client_behind_the_groups_window_bars_no_station() {
    const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
    const UP6: WmmUserPriority = WmmUserPriority::UP6;
    on_both(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        group_before_a_sleeper(engine, &mut around);
        offer_of(engine, &mut around, (TO_ALL, UP0), 21..24);
        beacon_went(engine, &mut around);
        offer_of(engine, &mut around, (CLIENT_B, UP6), 11..12);
        offer_of(engine, &mut around, (ACCESS_POINT_ADDRESS, UP6), 1..4);
        for _ in 0..2 {
            around.port.set_air(VOICE, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(VOICE, Air::Hold);
        }
        assert_eq!(went(&around), [21, 1, 2, 3], "the client waits");
    });
}

/// In best effort the group's frame goes before the station's too, so the window is as long as the
/// group's own frames. The station goes where no frame of the group lies: as the network has not
/// written the next one yet.
#[test]
fn in_best_effort_the_group_goes_before_the_station_in_its_window() {
    for pace in [Pace::AtOnce, Pace::Later] {
        on_both(|engine, mut around| {
            group_before_a_sleeper(engine, &mut around);
            offer_of(engine, &mut around, (TO_ALL, UP0), 21..24);
            offer_of(engine, &mut around, (ACCESS_POINT_ADDRESS, UP0), 1..2);
            assert_eq!(went(&around), [1], "the group waits for its beacon");
            beacon_went(engine, &mut around);
            offer_of(engine, &mut around, (ACCESS_POINT_ADDRESS, UP0), 2..3);
            around.net.pace = pace;
            for _ in 0..5 {
                ends(engine, &mut around, Air::Ack);
                if pace == Pace::Later && went(&around).len() == 4 {
                    while !around.net.held.is_empty() {
                        around.net.answer_oldest();
                    }
                    let _ = engine.offered(&mut around.turn());
                }
            }
            let expected: &[u32] = match pace {
                Pace::AtOnce => &[1, 21, 22, 23, 2],
                Pace::Later => &[1, 21, 2],
            };
            assert_eq!(went(&around)[..expected.len()], *expected);
        });
    }
}

/// With the last frame of the group the window is over, and the client and the station take their
/// turns.
#[test]
fn the_groups_window_keeps_back_our_clients_alone() {
    on_both(|engine, mut around| {
        group_before_a_sleeper(engine, &mut around);
        offer_of(engine, &mut around, (TO_ALL, UP0), 21..24);
        assert!(went(&around).is_empty());
        beacon_went(engine, &mut around);
        offer_of(engine, &mut around, (CLIENT_B, UP0), 11..12);
        offer_of(engine, &mut around, (ACCESS_POINT_ADDRESS, UP0), 1..2);
        for _ in 0..4 {
            ends(engine, &mut around, Air::Ack);
        }
        let went = went(&around);
        assert_eq!(went[..3], [21, 22, 23]);
        assert!(went.contains(&1) && went.contains(&11), "{went:?}");
    });
}

/// Each interface's receive rule is set at its own address, with what is done with its protected
/// frames, changed and ended by itself.
#[test]
fn each_interfaces_rule_is_set_at_its_own_address() {
    use oer_protocols_ieee80211_contracts_lower_mac::{
        AccessPoint, AccessPointReceive, InterfaceProtection, InterfaceProtection::Open,
        ReceiveRule as Rules, Station, StationReceive, SupportedFilter,
    };
    use oer_protocols_ieee80211_wire::security::Spp;
    on_both(|engine, mut around| {
        let own = |octets| Some(IndividualAddress::new(Eui48::new(octets)).unwrap());
        let receive = |around: &Around<'_, _>| {
            (
                around
                    .port
                    .interface_state::<Station>()
                    .receive
                    .map(|rule| rule.address),
                around
                    .port
                    .interface_state::<AccessPoint>()
                    .receive
                    .map(|rule| rule.address),
            )
        };
        let protection = |around: &Around<'_, _>| {
            (
                around
                    .port
                    .interface_state::<Station>()
                    .receive
                    .map(|rule| rule.protection),
                around
                    .port
                    .interface_state::<AccessPoint>()
                    .receive
                    .map(|rule| rule.protection),
            )
        };
        let sealed = InterfaceProtection::Ccmp128(Spp::NotNegotiated);
        macro_rules! rule {
            ($of:ident, $is:ident) => {
                match flowing!(engine, $of).rule() {
                    ReceiveRule::$is(rule) => rule,
                    _ => panic!("the rule is not {}", stringify!($is)),
                }
            };
        }
        // What they were linked by ends.
        rule!(station, Set).end(&mut around.port);
        rule!(access_point, Set).end(&mut around.port);
        assert_eq!(receive(&around), (None, None));
        assert_eq!(protection(&around), (None, None));
        rule!(station, Off).set(&StationReceive::OtherBssManagement, Open, &mut around.port);
        assert_eq!(receive(&around), (own(STATION), None));
        let members = SupportedFilter::new(Rules::BSS_MEMBER).unwrap();
        rule!(access_point, Off).set(
            &AccessPointReceive { filter: members },
            sealed,
            &mut around.port,
        );
        assert_eq!(receive(&around), (own(STATION), own(OWN)));
        rule!(station, Set).change(
            &StationReceive::OtherBssManagement,
            sealed,
            &mut around.port,
        );
        assert_eq!(protection(&around), (Some(sealed), Some(sealed)));
        rule!(station, Set).end(&mut around.port);
        assert_eq!(receive(&around), (None, own(OWN)));
        rule!(station, Off).set(&StationReceive::OtherBssManagement, Open, &mut around.port);
        assert_eq!(receive(&around), (own(STATION), own(OWN)));
        assert_eq!(protection(&around), (Some(Open), Some(sealed)));
    });
}

/// A Public Action to a group that names no BSS speaks to both interfaces, and is one unit; to one
/// whose other's data does not flow it is that one's alone. One that names our BSS is its own.
#[test]
fn a_public_action_to_everybody_is_read_for_both_interfaces() {
    on_both(|engine, mut around| {
        let action = |bssid: [u8; 6]| {
            let mut frame = std::vec![0xd0, 0, 0, 0];
            frame.extend([0xff; 6]);
            frame.extend([2, 0, 0, 0, 0, 0x70]);
            frame.extend(bssid);
            // Public, vendor-specific.
            frame.extend([0, 0, 4, 9]);
            frame
        };
        let mut lands = |bssid| {
            around.port.land(&action(bssid), meta());
            let _ = engine.received(&mut around.turn());
            let last = around.told.of.last().map(|(_, role)| *role);
            (around.told.frames.len(), around.told.both, last)
        };
        let to_both = lands([0xff; 6]);
        assert_eq!(to_both, (1, 1, Some(VifRole::Station)));
        let to_ours = lands(OWN);
        assert_eq!(to_ours, (2, 1, Some(VifRole::AccessPoint)));
    });
}
