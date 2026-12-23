//! An engine of both interfaces: a station and an access point of two clients over one
//! port. Whose a received frame is, the air and the buffers that both share, and what the
//! stop of one leaves of the other.

use super::receive::{addba, beacon, data, meta, qos_data, tags};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::TxEstimate;
use oer_protocols_ieee80211_testing_model::StationAccessPointModel;

/// The radio's peers: the station's access point, then the clients.
pub(super) const PEERS: usize = 3;
/// Our own access point's address, which is not the station's.
pub(super) const OWN: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
/// The network's names of the peers.
const UP: u8 = 0;
const A: u8 = 1;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const MUCH: TxEstimate = TxEstimate::Estimated(Duration::from_millis(50));

pub(super) type Layout = StationAccessPointModel<2>;

pub(super) type BothEngine<
    'id,
    const LENT: usize = 8,
    const P: usize = MODEL_PLACES,
    const W: usize = MODEL_WINDOW,
> = EngineOfBoth<
    'id,
    ModelPort<'id, Layout, P, Frame, QueueId<PEERS>>,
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
    W,
>;

/// The flowing data of one interface of `$engine`.
macro_rules! flowing {
    ($engine:expr, $part:ident) => {
        match $engine.$part() {
            DataPlace::Flowing(flowing) => flowing,
            DataPlace::Stopped(_) | DataPlace::Rested(_) => panic!("the data flows"),
        }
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

pub(super) use {flowing, linked};

/// Our access point's open link to `client`.
fn own_client(client: [u8; 6]) -> NewLink<ModelLink> {
    let mut link = client_link(client);
    link.data.header = DataHeaderTemplate::to_client(
        IndividualAddress::new(Eui48::new(client)).unwrap(),
        IndividualAddress::new(Eui48::new(OWN)).unwrap(),
        PeerQos::Qos,
        LinkProtection::Open,
    );
    link
}

pub(super) fn addresses() -> BothAddresses {
    let own = IndividualAddress::new(Eui48::new(OWN)).unwrap();
    BothAddresses::new(station_address(), own).expect("two addresses")
}

/// Both flowing, the gate open, the access point and both clients linked.
pub(super) fn both<'e, 'id, const LENT: usize, const P: usize, const W: usize>(
    run: Running<'id, Layout, P>,
    slot: &'e mut MaybeUninit<BothEngine<'id, LENT, P, W>>,
) -> (
    &'e mut BothEngine<'id, LENT, P, W>,
    Around<'id, Layout, P>,
    oer_protocols_ieee80211_contracts_lower_mac::Running<'id>,
    oer_protocols_ieee80211_contracts_lower_mac::StopRight<'id>,
) {
    let Running {
        port,
        data: rights,
        gate,
        running,
        live,
        right,
    } = run;
    let mut around = Around::new(port, live, Net::new());
    let bss = BssData {
        edca: lives(HOUR),
        ..BssData::unknown()
    };
    let memory = contexts::<2>();
    let engine = BothEngine::place(slot, 4, POLICY, (bss, bss), rights, gate, memory);
    {
        let DataPlace::Rested(station) = engine.station() else {
            panic!("a new engine's data rests");
        };
        let mut station = station.flows(addresses());
        let _ = open_gate!(station, around);
        let PeerPlace::Free(free) = station.access_point() else {
            panic!("the access point is free");
        };
        let link = station_link(2, HOUR);
        let _ = free.link(link, Carrying::Carrying, &mut around.turn());
    }
    start_access_point(engine, &mut around);
    (engine, around, running, right)
}

/// Our access point's data flows from rest, both clients linked.
fn start_access_point<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut BothEngine<'id, LENT, P, W>,
    around: &mut Around<'id, Layout, P>,
) {
    let DataPlace::Rested(ap) = engine.access_point() else {
        panic!("its data rests");
    };
    let mut ap = ap.flows(addresses());
    for (client, address) in [(0, CLIENT_A), (1, CLIENT_B)] {
        let PeerPlace::Free(free) = ap.client(Client::new(client).unwrap()) else {
            panic!("the client is free");
        };
        let _ = free.link(own_client(address), Carrying::Carrying, &mut around.turn());
    }
}

/// Run `act` over both interfaces.
fn on_both(act: impl for<'e, 'id> FnOnce(&'e mut BothEngine<'id>, Around<'id, Layout>)) {
    running::<Layout, _>(|run| {
        let mut slot = MaybeUninit::<BothEngine<'_>>::uninit();
        let (engine, around, _, _) = both(run, &mut slot);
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
    engine: &mut BothEngine<'id, LENT, P, W>,
    around: &mut Around<'id, Layout, P>,
    air: Air,
) {
    around.port.set_air(BEST_EFFORT, air);
    let _ = engine.transmitted(TxFacts::DUE, Signal::Quiet, &mut around.turn());
    around.port.set_air(BEST_EFFORT, Air::Hold);
}

/// The network offers the MSDUs `ids` of best effort to `destination`.
fn offer<'id>(
    engine: &mut BothEngine<'id>,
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
    let probe = || {
        let mut frame = beacon(1);
        frame[0] = 0x40;
        frame
    };
    let station = |peer| (peer, VifRole::Station);
    let ap = |peer| (peer, VifRole::AccessPoint);
    // Each frame, and whose it is: delivered as its tag, or told.
    let table: [(Vec<u8>, Whither); 13] = [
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
        (to([0xff; 6], probe()), Whither::Told(ap(None))),
        (to(STATION, beacon(2)), Whither::Told(station(Some(UP)))),
        (to(OWN, probe()), Whither::Told(ap(None))),
        (to_own(CLIENT_A, beacon(3)), Whither::Told(ap(Some(A)))),
        (to([2, 0, 0, 0, 0, 0x55], beacon(4)), Whither::Nobody),
    ];
    for (index, (frame, whither)) in table.into_iter().enumerate() {
        on_both(|engine, mut around| {
            let tag = *frame.last().unwrap();
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
            let refusals = flowing!(engine, station).refusals();
            let got = (tags(&around), around.told.of.clone(), refusals.foreign);
            let expected = match whither {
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
        assert_eq!(around.told.replies, [UP], "the station's agreement");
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
            let _ = named.tx_agreement(64, &mut around.turn());
        });
        // A chain of another client holds the queue, so that its frames are laid and stay.
        offer(engine, &mut around, CLIENT_B, 90..91);
        offer(
            engine,
            &mut around,
            CLIENT_A,
            100..100 + MODEL_TX_BUFFERS as u32,
        );
        while engine.round(&mut around.turn()) == Rest::Round {}
        let free = |around: &Around<'_, Layout>| {
            crate::record::free::<_, PEERS, MODEL_TX_BYTES, MODEL_TX_BUFFERS>(&around.port)
        };
        assert_eq!(
            laid(&around).len(),
            MODEL_TX_BUFFERS,
            "every buffer is laid"
        );
        assert_eq!(free(&around), 0, "both interfaces' frames are counted");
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
                let _ = flowing!(engine, station).stop(&mut around.turn());
                assert!(matches!(engine.station(), DataPlace::Stopped(_)));
            } else {
                let _ = flowing!(engine, access_point).stop(&mut around.turn());
                assert!(matches!(engine.access_point(), DataPlace::Stopped(_)));
            }
            assert_eq!(engine.rx_held(), (1, 0), "the other's unit waits on");
            let laid_now = laid(&around);
            assert!(
                laid_now.iter().all(|id| *id == 1 || *id >= 100),
                "{laid_now:?}"
            );
            assert_eq!(around.net.home(), [1, 2, 3, 100], "what waited ended");
            let refused = |engine: &BothEngine<'_>| {
                let refusals = engine.rx_refusals();
                (refusals.link_held, refusals.foreign)
            };
            assert_eq!(refused(engine), (0, 0), "what went back is no refusal");

            // The room comes, and the stopped one's frames find nobody.
            around.net.copy_room = 4;
            around.port.land(&received(station_stops, 3, 14), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(tags(&around), [12]);
            assert_eq!(refused(engine), (0, 1));

            let lessons = around.rates.lessons;
            ends(engine, &mut around, Air::Ack);
            assert_eq!(
                around.rates.lessons, lessons,
                "an ended link's teaches nothing"
            );
            for _ in 0..3 {
                ends(engine, &mut around, Air::Ack);
            }
            assert_eq!(went(&around), [1, 100, 101, 102]);
            assert!(laid(&around).is_empty());
        });
    }
}

/// The station's key is to be removed, which waits for its chain on the air, and its data
/// stops. The chain ends while the access point's data flows: nothing is written and nothing
/// told, since the end of a stopped interface's keys is the radio's stop.
#[test]
fn a_stopped_interface_writes_no_key_beside_the_others_data() {
    on_both(|engine, mut around| {
        linked!(engine, up, |peer| {
            let _ = peer.unlink(&mut around.turn());
        });
        {
            let mut data = flowing!(engine, station);
            let PeerPlace::Free(free) = data.access_point() else {
                panic!("the access point is free");
            };
            let mut link = station_link(2, HOUR);
            link.link.data.header = DataHeaderTemplate::to_access_point(
                OwnAddress::new(station_address()),
                Bssid::new(access_point_address()).unwrap(),
                PeerQos::Qos,
                LinkProtection::Ccmp,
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
        linked!(engine, up, |mut peer| {
            let KeyPlace::Installed(installed) = peer.key() else {
                panic!("the key is installed");
            };
            let _ = installed.remove(&mut around.turn());
        });
        assert_eq!(around.told.keys, [KeyWritten::Installed], "it waits");
        let _ = flowing!(engine, station).stop(&mut around.turn());
        ends(engine, &mut around, Air::Ack);
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.told.keys, [KeyWritten::Installed]);
        assert!(around.port.pairwise_installed().is_some());
        offer(engine, &mut around, CLIENT_A, 100..101);
        assert_eq!(went(&around), [1, 100]);
    });
}

/// The network has room for one frame. The station's A-MSDU of two waits for more, and a
/// client's unit behind it. The station's stop takes the first away: the other goes in that
/// turn, since no event of its own would come for it.
#[test]
fn what_waited_behind_a_stopped_interfaces_unit_goes_at_its_stop() {
    on_both(|engine, mut around| {
        (around.net.lend_limit, around.net.copy_room) = (0, 1);
        around
            .port
            .land(&receive::amsdu_numbered(1, &[1, 2]), meta());
        around
            .port
            .land(&to_own(CLIENT_A, data(1, receive::IPV4, 3)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(engine.rx_held(), (2, 0));
        let _ = flowing!(engine, station).stop(&mut around.turn());
        assert_eq!(tags(&around), [3]);
    });
}

/// One interface's data stopped, then the other's, then the radio: both rest, and both
/// flow in the next run as in the first.
#[test]
fn both_rest_at_the_radios_stop_and_flow_again() {
    running::<Layout, _>(|run| {
        let mut slot = MaybeUninit::<BothEngine<'_>>::uninit();
        let (engine, mut around, radio, mut right) = both(run, &mut slot);
        offer(engine, &mut around, CLIENT_A, 1..3);
        offer(engine, &mut around, ACCESS_POINT_ADDRESS, 3..4);
        let _ = flowing!(engine, station).stop(&mut around.turn());
        let _ = flowing!(engine, access_point).stop(&mut around.turn());
        assert_eq!(around.net.answers.len(), 0);
        let _ = engine.round(&mut around.turn());
        around.live = None;
        let mut seen = Seen::default();
        let (_radio, live) =
            crate::model::cycle(&mut around.port, radio, &mut right, |port, stopped| {
                let DataPlace::Stopped(station) = engine.station() else {
                    panic!("its data is stopped");
                };
                station.rest(stopped, port, &mut seen);
                let DataPlace::Stopped(ap) = engine.access_point() else {
                    panic!("its data is stopped");
                };
                ap.rest(stopped, port, &mut seen);
            });
        assert_eq!(
            seen.0,
            [Event::Lost(DataLoss::Indeterminate)],
            "the chain out"
        );
        assert!(laid(&around).is_empty());
        around.live = Some(live);
        start_access_point(engine, &mut around);
        {
            let mut data = flowing!(engine, access_point);
            let _ = open_gate!(data, around);
        }
        let before = around.port.published().len();
        offer(engine, &mut around, CLIENT_A, 5..6);
        assert_eq!(went(&around)[before..], [5]);
        assert!(matches!(engine.station(), DataPlace::Rested(_)));
    });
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
            assert_eq!(around.told.replies, [UP, A]);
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
            let back = match BothEngine::<'_, 8, MODEL_PLACES, MODEL_WINDOW>::whose(peer) {
                Whose::AccessPoint => linked!(engine, up, |linked| linked.peer()),
                Whose::Client(client) => {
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
    type StationAlone = StationEngine<'static, 8>;
    type ApAlone = ApEngine<'static, 2, 8>;
    let (station, ap) = (
        size_of::<StationPart<'static>>(),
        size_of::<ApPart<'static, 2>>(),
    );
    let queues = size_of::<TxQueues<3>>() - size_of::<TxQueues<2>>();
    std::println!(
        "engine: station {} (its part {station}), access point of two {} (its part {ap}), \
         both {} (a peer's queues {queues})",
        size_of::<StationAlone>(),
        size_of::<ApAlone>(),
        size_of::<BothEngine<'static>>(),
    );
    assert!(size_of::<BothEngine<'static>>() <= size_of::<ApAlone>() + station + queues);
}
