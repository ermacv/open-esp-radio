//! One interface of two stops whole and begins again, all by its controller's commands, while a chain
//! of the other is on the air: what the port holds of the other is as it was, and the take-down goes
//! in its order, the rule, the keys, the TSF.

use super::both::{BothEngine, Layout, both, flowing, has_stopped, linked, stop_one, to_own, went};
use super::clients_commanded::{self, A, facts, keys, protected};
use super::receive::{addba, meta};
use super::*;
use crate::plane::DataLink;
use oer_protocols_ieee80211_contracts_lower_mac::{StationReceive, SupportedFilter, TsfIs};
use oer_protocols_ieee80211_testing_model::{InterfaceState, Programmed};
use oer_protocols_ieee80211_wire::security::Spp;

const UP0: WmmUserPriority = WmmUserPriority::UP0;

/// Whose chain is on the air as the interface stops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OnTheAir {
    /// The other's, and a frame of its own is laid behind it.
    Others,
    /// Its own, and a frame of the other's is laid behind it.
    Own,
}

const fn other(side: VifRole) -> VifRole {
    match side {
        VifRole::Station => VifRole::AccessPoint,
        VifRole::AccessPoint => VifRole::Station,
    }
}

/// The interface of `side` begins by its commands: its rule, its link under a key, its data; the
/// access point with its group's key and its TSF besides. It runs a receive agreement then.
fn begins<'id>(engine: &mut BothEngine<'_, 'id>, around: &mut Around<'id, Layout>, side: VifRole) {
    match side {
        VifRole::Station => {
            let tickets = super::commanded::tickets;
            let filter = SupportedFilter::new(
                oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER,
            );
            let rule = StationReceive::Bss {
                network: access_point_network(),
                filter: filter.unwrap(),
            };
            let sealed = InterfaceProtection::Ccmp128(Spp::NotNegotiated);
            let mut link = station_link(2, HOUR);
            link.link.data.ends = DataLinkEnds::to_access_point(
                OwnAddress::new(station_address()),
                Bssid::new(access_point_address()).unwrap(),
                PeerQos::Qos,
            );
            let facts = LinkFacts::Made(DataLink {
                bss: link.bss,
                peer: link.link.data,
                rates: link.rates,
            });
            for command in [
                StationCommand::Receive(tickets().receive, rule, sealed),
                StationCommand::Link(tickets().link, Occupied::fill(leaked(), facts)),
            ] {
                let _ = engine.command(command, &mut around.turn());
            }
            linked!(engine, up, |mut peer| {
                let KeyPlace::Empty(empty) = peer.key() else {
                    panic!("its last key is gone");
                };
                let _ = empty.install(new_key(1), &mut around.turn());
            });
            let release = StationCommand::Release(tickets().release, LetGo::Now);
            let _ = engine.command(release, &mut around.turn());
            while engine.ended(&mut around.port).is_some() {}
        }
        VifRole::AccessPoint => {
            let start = clients_commanded::tickets().start;
            let _ = engine.bss(
                BssCommand::Start(start, facts(), keys()),
                &mut around.turn(),
            );
            let tell = |word| ClientCommand {
                client: A,
                ticket: (),
                word,
            };
            let mut link = protected(CLIENT_A);
            // An ADDBA in the open is taken.
            link.link.management = clients_commanded::OPEN;
            let link = tell(ClientWord::Link(link));
            let _ = engine.client(link, &mut around.turn());
            linked!(engine, 0, |mut peer| {
                let KeyPlace::Empty(empty) = peer.key() else {
                    panic!("its last key is gone");
                };
                let _ = empty.install(key_of(CLIENT_A, 2), &mut around.turn());
            });
            while engine.client_ended().is_some() {}
            let _ = engine.client(tell(ClientWord::Release), &mut around.turn());
            while engine.client_ended().is_some() {}
            while engine.bss_ended(&mut around.port).is_some() {}
        }
    }
    // Its first beacon goes meanwhile.
    let _ = engine.transmitted(&mut around.turn());
}

/// Beside a station that waits for nothing, a BSS of ours keeps RF open from its start to its stop.
#[test]
fn a_bss_beside_the_station_is_who_waits_for_the_air() {
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let (engine, mut around, ..) = both(run, &mut slot);
        around.port.set_air_of(TxContender::Beacon, Air::Ack);
        let side = VifRole::AccessPoint;
        for _ in 0..2 {
            stops(engine, &mut around, side);
            assert!(stopped(engine, &mut around, side));
            assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);
            begins(engine, &mut around, side);
            assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        }
    });
}

/// Of `side`, what the port holds.
fn holds(around: &Around<'_, Layout>, side: VifRole) -> InterfaceState {
    let state = around.port.state();
    match side {
        VifRole::Station => state.station,
        VifRole::AccessPoint => state.access_point,
    }
}

/// The network has the MSDU `id` for the peer of `side`.
fn offers<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
    side: VifRole,
    id: u32,
) {
    let to = match side {
        VifRole::Station => ACCESS_POINT_ADDRESS,
        VifRole::AccessPoint => CLIENT_A,
    };
    around.net.offer(id, UP0, to);
    let _ = engine.offered(&mut around.turn());
}

fn stops<'id>(engine: &mut BothEngine<'_, 'id>, around: &mut Around<'id, Layout>, side: VifRole) {
    let _ = match side {
        VifRole::Station => stop_one!(engine, around, station),
        VifRole::AccessPoint => stop_one!(engine, around, access_point),
    };
}

fn stopped<'id>(
    engine: &mut BothEngine<'_, 'id>,
    around: &mut Around<'id, Layout>,
    side: VifRole,
) -> bool {
    match side {
        VifRole::Station => has_stopped!(engine, around, station),
        VifRole::AccessPoint => has_stopped!(engine, around, access_point),
    }
}

/// The steps of a take-down, by their order: the rule, the links with their agreements and keys, the
/// TSF.
fn step(programmed: Programmed, side: VifRole) -> u8 {
    match programmed {
        Programmed::Receive(of, None) if of == side => 0,
        Programmed::Agreement(of, _, None) if of == side => 1,
        Programmed::Pairwise(of, _, None) if of == side => 1,
        Programmed::Group(of, _, None) if of == side => 1,
        Programmed::Tsf(TsfIs::Stopped) if side == VifRole::AccessPoint => 2,
        other => panic!("{other:?} is no step of the stop of {side:?}"),
    }
}

/// Either interface stops by its command, over the other's chain and over its own, begins again on the
/// same places with the other's chain still out, and both go on.
#[test]
fn one_interface_stops_whole_and_begins_again_beside_the_others_chain() {
    for side in [VifRole::Station, VifRole::AccessPoint] {
        for on_the_air in [OnTheAir::Others, OnTheAir::Own] {
            running::<Layout, _>(|run| {
                let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
                let (engine, mut around, ..) = both(run, &mut slot);
                around.port.set_air_of(TxContender::Beacon, Air::Ack);
                for each in [VifRole::Station, VifRole::AccessPoint] {
                    // The links that the tests begin with.
                    stops(engine, &mut around, each);
                    assert!(stopped(engine, &mut around, each));
                    begins(engine, &mut around, each);
                }
                around.port.land(&addba(0), meta());
                around.port.land(&to_own(CLIENT_A, addba(0)), meta());
                let _ = engine.received(&mut around.turn());
                // What is on the voice queue goes: the first beacon and the answers to both.
                around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
                for _ in 0..4 {
                    let _ = engine.transmitted(&mut around.turn());
                }
                let whole = |state: &InterfaceState| {
                    state.receive.is_some()
                        && state.pairwise.iter().any(Option::is_some)
                        && state.agreements.iter().any(Option::is_some)
                };
                assert!(whole(&holds(&around, side)) && whole(&holds(&around, other(side))));

                let (first, second) = match on_the_air {
                    OnTheAir::Others => (other(side), side),
                    OnTheAir::Own => (side, other(side)),
                };
                offers(engine, &mut around, first, 1);
                offers(engine, &mut around, second, 2);
                assert_eq!(went(&around), [1]);
                let others = holds(&around, other(side));
                let written = around.port.record().len();

                stops(engine, &mut around, side);
                assert_eq!(
                    stopped(engine, &mut around, side),
                    on_the_air == OnTheAir::Others,
                    "{side:?}: it ends once nothing of it is on the air"
                );
                if on_the_air == OnTheAir::Own {
                    // Its chain ends, and the other's goes and stays on the air.
                    around.port.set_air(BEST_EFFORT, Air::Ack);
                    let _ = engine.transmitted(&mut around.turn());
                    around.port.set_air(BEST_EFFORT, Air::Hold);
                    assert!(stopped(engine, &mut around, side));
                }
                let steps = around.port.record()[written..].iter();
                let steps: Vec<_> = steps.map(|programmed| step(*programmed, side)).collect();
                assert!(steps.is_sorted(), "{side:?}: {steps:?}");
                let last = match side {
                    VifRole::Station => 1,
                    VifRole::AccessPoint => 2,
                };
                assert_eq!((steps[0], steps.last()), (0, Some(&last)));
                let left = holds(&around, side);
                assert!(left.receive.is_none() && left.tsf.is_none());
                assert!(left.pairwise.iter().all(Option::is_none));
                assert!(left.groups.iter().all(Option::is_none));
                assert!(left.agreements.iter().all(Option::is_none));
                assert_eq!(left.protection, InterfaceProtection::Open);
                assert_eq!(holds(&around, other(side)), others, "the other's are there");
                let chain = went(&around).last().copied();

                begins(engine, &mut around, side);
                assert_eq!(holds(&around, other(side)), others);
                assert_eq!(went(&around).last().copied(), chain, "the other's is out");
                offers(engine, &mut around, side, 3);
                offers(engine, &mut around, other(side), 4);
                around.port.set_air(BEST_EFFORT, Air::Ack);
                for _ in 0..3 {
                    let _ = engine.transmitted(&mut around.turn());
                }
                let mut later: Vec<_> = went(&around);
                later.retain(|id| *id > 2);
                later.sort_unstable();
                assert_eq!(later, [3, 4], "both go on");
                assert!(around.port.counts().sealed_well());
            });
        }
    }
}
