//! The cases of a radio of both roles on one hart: the engine of a station and of an access point with places for fifteen
//! clients over the chip's port, and a bridge to a network of each. **One role works and the other is linked and silent**, so a case
//! stands beside the same one of a program with that role alone, and what differs is the cost of the other. The network behind the
//! silent role is not made: it would not be woken.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Waker};
use oer_portable_values_bounded::Index;

use crate::port::Nobody;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_bridges_ieee80211_ethernet::{Interface as Between, Lanes, Marks};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, InterfaceProtection, InterfaceRights, PhyRate,
    ReceiveRule as Rule, SupportedFilter, TransmitGate,
};
use oer_protocols_ieee80211_contracts_lower_mac::{StopRight, Stopped, SupportedChannel};
use oer_protocols_ieee80211_core_datapath::engine::{
    BothAddresses, Carrying, Client, EngineOfBoth, FragmentContext, InterfacePolicy, NamePlace,
    PeerPlace, ReceiveRule, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::UnitDesk;
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioCommand, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::access_point::{self, LaneTickets};
use oer_protocols_ieee80211_runtime::heard::RadioUnits;
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, Around, Up};
use oer_protocols_ieee80211_runtime::radio;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_network_core::{Brand, NetworkClaim, with_local_network};
use oer_soc_espressif_esp32s31_ieee80211::{
    CHAIN, Gathering as _, Gathers, HEARD, HEARD_SHARES, LENDING, LENT, MPDU, MSDU, RECEIVE,
    STAGING, WINDOW,
};

use crate::clients;
use crate::port::{Caps, ChipPort};
use crate::radio::Session;
use crate::role::{BUFFERS, CLIENTS, PEERS, ROUTER};
use crate::says::{Axis, asked, cases, frames, grows, of_clients, over};
use crate::whole::{
    Cut, Joined, Moves, NetLanes, NetPort, NetRadio, NoDraw, OfNetwork, OfRadio, Rounds,
    Way as Plays, address, plays,
};
use crate::{link, role};
use oer_hil_plan::radio::DATAGRAMS;
use oer_protocols_bridges_ieee80211_ethernet::Both;
use oer_protocols_ieee80211_contracts_lower_mac::{Station, StationReceive};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_runtime::level::BothEnds;
use oer_protocols_ieee80211_runtime::station;
use oer_protocols_ieee80211_wire::phy::HtRate;
use oer_soc_espressif_esp32s31_ieee80211::{access_point as own, station as its};

type Engine<'r, 'p, 'id, T, S, C, Q, W> = EngineOfBoth<
    'r,
    'id,
    ChipPort<'p, 'id>,
    OneRate,
    PEERS,
    CLIENTS,
    LENT,
    { its::GROUPS },
    { its::AGREEMENTS },
    { own::GROUPS },
    { own::AGREEMENTS },
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    station::StationTicket<T>,
    LaneTickets<S, C, Q, W, CLIENTS>,
>;
type Networks<'a, 't, B, O> = Both<'a, NetRadio<'t, B>, NetRadio<'t, O>, CLIENTS>;

/// Whose network plays.
#[derive(Clone, Copy)]
enum Works {
    Station,
    AccessPoint,
}

type OfTheLife<'id> = (
    Stopped<'id>,
    StopRight<'id>,
    (
        InterfaceRights<'id, Station, 1, { its::GROUPS }, { its::AGREEMENTS }>,
        InterfaceRights<'id, AccessPoint, CLIENTS, { own::GROUPS }, { own::AGREEMENTS }>,
    ),
    TransmitGate<'id>,
);

/// The case that the evaluator asks for.
pub(crate) fn run<'id>(
    port: &mut ChipPort<'_, 'id>,
    life: OfTheLife<'id>,
    session: Session<'_>,
    channel: SupportedChannel<Caps>,
) -> ! {
    let case = asked(&WAYS, &GROWS, &MAKES);
    with_local_network(|joined| {
        with_local_network(|served| {
            let all = pin!(generation(async |radio| {
                generation(async |units| {
                    generation(async |of_station| {
                        generation(async |bss| {
                            generation(async |clients| {
                                generation(async |queries| {
                                    generation(async |watches| {
                                        both(
                                            (joined, served),
                                            port,
                                            life,
                                            (session, channel),
                                            (radio, units),
                                            (of_station, (bss, clients, queries, watches)),
                                            case,
                                        );
                                    })
                                    .await
                                })
                                .await
                            })
                            .await
                        })
                        .await
                    })
                    .await
                })
                .await
            }));
            let _ = all.poll(&mut Context::from_waker(Waker::noop()));
        });
    });
    over()
}

/// The bridge to one network of brand `B`: the radio's end and the network's.
fn bridged<'t, B: Brand + 't>(
    between: Between,
) -> (&'t mut NetRadio<'t, B>, &'t mut NetPort<'t, B>) {
    let lanes: &mut NetLanes<'_, B> = Box::leak(Box::new(Lanes::new(
        OfNetwork(AtomicWaker::new()),
        OfNetwork(AtomicWaker::new()),
        OfRadio,
        OfRadio,
        OfRadio,
        OfRadio,
    )));
    lanes.split(
        Box::leak(Box::new(Marks::new())),
        (
            Box::leak(Box::new(MaybeUninit::uninit())),
            Box::leak(Box::new(MaybeUninit::uninit())),
        ),
        between,
    )
}

fn both<'id, B: Brand, O: Brand, R, U, T, S, C, Q, W>(
    (right, ours): (NetworkClaim<B>, NetworkClaim<O>),
    port: &mut ChipPort<'_, 'id>,
    (stopped, release, rights, gate): OfTheLife<'id>,
    (mut session, channel): (Session<'_>, SupportedChannel<Caps>),
    grants: (Grant<R>, Grant<U>),
    (of_station, of_the_role): (Grant<T>, (Grant<S>, Grant<C>, Grant<Q>, Grant<W>)),
    ((way, works), linked): (Way, u8),
) {
    let (its_radio, its_net) = bridged::<B>(Between::Station);
    let (own_radio, own_net) = bridged::<O>(Between::AccessPoint);
    let mut radio: Networks<'_, '_, B, O> = Both::new(its_radio, own_radio);
    let now = Cell::new(Instant::from_micros(1));
    let mut room = Box::new(MaybeUninit::uninit());
    let mut fragments = [const { FragmentContext::new() }; 3];
    let mut engine: Occupied<'_, Engine<'_, '_, '_, T, S, C, Q, W>> = Engine::place(
        &mut room,
        (Gathers::SHARES, LENDING),
        RECEIVE,
        (
            BothAddresses::of(role::addresses()),
            policy(its::AGREED, link::HT),
            policy(own::AGREED, clients::HT),
        ),
        rights,
        gate,
        &mut fragments,
    );
    let mut lanes = (Circulation::new(), Circulation::new(), Circulation::new());
    let mut role = (
        Circulation::new(),
        Circulation::new(),
        Circulation::new(),
        Circulation::new(),
    );
    let radio_ends = lanes.0.split(grants.0);
    let unit_ends = lanes.1.split(grants.1);
    let station_ends = lanes.2.split(of_station);
    let mut radio_lane = radio::RadioEnd {
        commands: radio_ends.receive,
        ends: radio_ends.raise,
    };
    let mut controller = radio::ControllerEnd {
        commands: radio_ends.send,
        ends: radio_ends.take,
    };
    macro_rules! ends {
        ($lane:expr, $of:expr) => {{
            let ends = $lane.split($of);
            access_point::Receives {
                commands: ends.receive,
                ends: ends.raise,
            }
        }};
    }
    let watches = role.3.split(of_the_role.3);
    let own_lane = access_point::RadioEnd {
        bss: ends!(role.0, of_the_role.0),
        clients: ends!(role.1, of_the_role.1),
        queries: ends!(role.2, of_the_role.2),
        watches: access_point::Receives {
            commands: watches.receive,
            ends: watches.raise,
        },
    };
    let mut role_lane = BothEnds {
        station: station::RadioEnd {
            commands: station_ends.receive,
            ends: station_ends.raise,
        },
        access_point: own_lane,
    };
    let mut told = Up::new(RadioUnits {
        desk: UnitDesk::new::<WINDOW, STAGING>(unit_ends.tickets, HEARD_SHARES),
        units: unit_ends.send,
        read: unit_ends.take,
    });
    let (mut machine, mut mover, mut keeper) = (
        MaybeUninit::uninit(),
        MaybeUninit::uninit(),
        MaybeUninit::uninit(),
    );
    let (machine, live) = MachineOf::<ChipPort<'_, 'id>>::place(&mut machine, stopped, release);
    let mut level = radio::Level {
        keeper: Keeper::place(&mut keeper, live),
        mover: Mover::place(&mut mover),
        machine,
        lane: &mut radio_lane,
    };
    let mut net_radio = Joined(&mut radio);
    let timer = Moves(&now);
    let (mut events, mut draws, mut reads) = ((), NoDraw, Rounds);
    macro_rules! serve {
        () => {
            level::serve(
                &mut level,
                &mut role_lane,
                &mut engine,
                Around {
                    port: &mut *port,
                    network: &mut net_radio,
                    events: &mut events,
                    draws: &mut draws,
                    reads: &mut reads,
                },
                &mut told,
                (&Nobody, &Nobody),
                &timer,
            )
        };
    }
    {
        let RadioTickets {
            asks: asked,
            runs: running,
        } = RadioTickets::of(radio_ends.tickets);
        controller.send(RadioCommand::Run {
            asks: asked,
            runs: running,
            on: channel,
        });
        let mut cx = Context::from_waker(Waker::noop());
        let mut starts = pin!(serve!());
        loop {
            now.set(now.get().saturating_add(Duration::from_micros(10)));
            let _ = starts.as_mut().poll(&mut cx);
            session.answers(&mut cx);
            if controller.take().is_some() {
                break;
            }
        }
    }
    macro_rules! turn {
        () => {
            Turn::<
                ChipPort<'_, 'id>,
                (
                    Joined<'_, Networks<'_, '_, B, O>>,
                    (),
                    Up<'_, U, _, _, PEERS, HEARD>,
                    NoDraw,
                ),
            > {
                port: &mut *port,
                network: &mut net_radio,
                events: &mut (),
                told: &mut told,
                draws: &mut NoDraw,
                now: now.get(),
            }
        };
    }
    let Some(filter) = SupportedFilter::new(Rule::BSS_MEMBER) else {
        panic!("the model filters so");
    };
    let Some(mut data) = engine.access_point() else {
        panic!("the data flows");
    };
    let ReceiveRule::Off(off) = data.rule() else {
        panic!("no rule is set");
    };
    off.set(
        &AccessPointReceive { filter },
        InterfaceProtection::Open,
        &mut *port,
    );
    let Some(filter) = SupportedFilter::new(Rule::BSS_MEMBER) else {
        panic!("the model filters so");
    };
    let Some(mut data) = engine.station() else {
        panic!("the data flows");
    };
    let ReceiveRule::Off(off) = data.rule() else {
        panic!("no rule is set");
    };
    let Some(network) =
        oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(address(ROUTER))
    else {
        panic!("the access point has a BSSID");
    };
    off.set(
        &StationReceive::Bss { network, filter },
        InterfaceProtection::Open,
        &mut *port,
    );
    macro_rules! named {
        ($peer:expr) => {
            let PeerPlace::Linked(mut linked) = $peer else {
                panic!("the peer is linked");
            };
            let NamePlace::Unnamed(tids) = linked.naming() else {
                panic!("no TID is named");
            };
            if tids.name(WmmUserPriority::UP0, &mut turn!()).is_err() {
                panic!("a link with QoS has TIDs");
            }
            let NamePlace::Named(tid) = linked.naming() else {
                panic!("nothing of the TID is on its way");
            };
            let _ = tid.tx_agreement(BlockAckWindow::constant::<{ CHAIN as u16 }>(), &mut turn!());
        };
    }
    let PeerPlace::Free(place) = data.access_point() else {
        panic!("no link is there");
    };
    let _ = place.link(link::to_the_router(), Carrying::Carrying, &mut turn!());
    named!(data.access_point());
    for client in 0..linked {
        let (Some(mut data), Ok(at)) = (engine.access_point(), Index::new(usize::from(client)))
        else {
            panic!("the data flows, and it is a client of the fifteen");
        };
        let at = Client::of_index(at);
        let PeerPlace::Free(place) = data.client(at) else {
            panic!("no client is there");
        };
        let link = clients::to_client(client);
        let _ = place.link(link, Carrying::Carrying, &mut turn!());
        named!(data.client(at));
    }

    // The data's level as the product serves it: a wake is a poll.
    let mut served = core::mem::ManuallyDrop::new(Box::pin(serve!()));
    let level = RefCell::new(|| {
        let mut cx = Context::from_waker(Waker::noop());
        if served.as_mut().poll(&mut cx).is_ready() {
            panic!("the installation is not released");
        }
    });
    let meanwhile = RefCell::new(Vec::new());
    macro_rules! plays {
        ($whose:ty, $net:expr, $right:expr, $interface:expr, $linked:expr) => {{
            let mut cut = Cut {
                port: $net,
                level: &level,
                meanwhile: &meanwhile,
            };
            plays::<$whose, _, _, _>(
                ($right, $interface),
                &mut cut,
                (&level, &meanwhile),
                &now,
                (way, $linked),
            );
        }};
    }
    match works {
        Works::Station => plays!(link::OfAStation, its_net, right, link::joins(), 1),
        Works::AccessPoint => {
            plays!(
                clients::OfAnAccessPoint,
                own_net,
                ours,
                clients::serves(),
                linked
            );
        }
    }
}

/// What an interface's data goes by, with receive agreements by `agreements`.
fn policy(agreements: BankShare, rate: HtRate) -> InterfacePolicy<Caps, PhyRate> {
    InterfacePolicy {
        bss: BssData::unknown(),
        rts: RtsThreshold::Off,
        agreements,
        rates: PhyRate::Ht(rate),
    }
}

/// What a case does, and whose network plays it.
type Way = (Plays, Works);

// The other role is linked: the station to its access point, and our access point to one client where the name says no more.
cases! {
    both_nothing: (Plays::Nothing, Works::Station), 1, 1_u16;
    both_received_1_by_the_station: (Plays::Received(1, 1), Works::Station), 1, 1_u16;
    both_received_8_by_the_station: (Plays::Received(8, 1), Works::Station), 1, 8_u16;
    both_sent_1_by_the_station: (Plays::Sent(1, 1), Works::Station), 1, 1_u16;
    both_sent_n_by_the_station: (Plays::Sent(CHAIN as u16, 1), Works::Station), 1, CHAIN;
    both_received_1_by_the_access_point: (Plays::Received(1, 1), Works::AccessPoint), 1, 1_u16;
    both_received_8_by_the_access_point: (Plays::Received(8, 1), Works::AccessPoint), 1, 8_u16;
    both_sent_1_by_the_access_point: (Plays::Sent(1, 1), Works::AccessPoint), 1, 1_u16;
    both_sent_n_by_the_access_point: (Plays::Sent(CHAIN as u16, 1), Works::AccessPoint), 1, CHAIN;
}

/// No more than a program's socket holds unread.
const RECEIVED: Axis = Axis::of(frames, DATAGRAMS, &[1, 4, 8, 32]);
const SENT: Axis = Axis::of(frames, CHAIN, &[1, 4, 8, 32]);

// By the clients of our access point, whichever role works: its frames go to one of them.
grows! {
    both_nothing_to_do: of_clients(CLIENTS), Axis::NONE
        => |clients, _| ((Plays::Nothing, Works::Station), clients as u8);
    both_received_by_station: of_clients(CLIENTS), RECEIVED
        => |clients, frames| ((Plays::Received(frames as u16, 1), Works::Station), clients as u8);
    both_sent_by_station: of_clients(CLIENTS), SENT
        => |clients, frames| ((Plays::Sent(frames as u16, 1), Works::Station), clients as u8);
    both_received_by_access_point: of_clients(CLIENTS), RECEIVED
        => |clients, frames| ((Plays::Received(frames as u16, 1), Works::AccessPoint), clients as u8);
    both_sent_by_access_point: of_clients(CLIENTS), SENT
        => |clients, frames| ((Plays::Sent(frames as u16, 1), Works::AccessPoint), clients as u8);
}
