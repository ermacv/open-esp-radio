//! The cases of an access point on one hart: a program with a socket, the network's service with its DHCP server, the
//! bridge, the engine of an access point with places for fifteen clients, and the chip's port, whole. The data's level is
//! the product's own (`level::serve`), as in a station's cases beside this. What a beacon takes is not in it, for none is
//! begun; what the controller does neither.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Waker};
use oer_portable_values_bounded::Index;

use crate::port::Nobody;
use oer_hil_plan::radio::DATAGRAMS;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_power::Dbm;
use oer_protocols_bridges_ieee80211_ethernet::{Interface as Between, Lanes, Marks};
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, InterfaceProtection, InterfaceRights, LinkMetric, PhyRate,
    ReceiveRule as Rule, SupportedFilter, TransmitGate,
};
use oer_protocols_ieee80211_contracts_lower_mac::{StopRight, Stopped, SupportedChannel};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, Client, ClientWord, EngineOfAccessPoint, FragmentContext, InterfacePolicy, NamePlace,
    Part, PeerPlace, ReceiveRule, Turn, WatchWord,
};
use oer_protocols_ieee80211_core_datapath::heard::UnitDesk;
use oer_protocols_ieee80211_core_datapath::plane::{
    BssData, ClientLink, HtLimits, LinkRates, PeerLink,
};
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioCommand, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, Idleness};
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::access_point::{self, LaneTickets};
use oer_protocols_ieee80211_runtime::heard::RadioUnits;
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, Around, Up};
use oer_protocols_ieee80211_runtime::radio;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::data::{DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtMcs, HtRate, PpduBandwidth};
use oer_protocols_ieee80211_wire::qos::{Priorities, Tid, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_network_core::{
    Age, Brand, Interface, Ipv4, LeaseTable, LeaseTime, Link, NetworkClaim, PrefixLength, Probe,
    Servers, Serving, ServingMtu, Terms, with_local_network,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_soc_espressif_esp32s31_ieee80211::{
    CHAIN, Gathering as _, Gathers, HEARD, HEARD_SHARES, LENDING, LENT, MPDU, MSDU, RECEIVE,
    STAGING, WINDOW,
};

use crate::port::{Caps, ChipPort};
use crate::radio::Session;
use crate::role::{ACCESS_POINT, AGREED, AGREEMENTS, BUFFERS, CLIENTS, GROUPS, PEERS};
use crate::says::{Axis, asked, cases, frames, grows, of_clients, over};
use crate::whole::{
    Cut, Joined, Moves, NetLanes, NetPort, NetRadio, NoDraw, OUR_IP, OfNetwork, OfRadio, Power,
    Rounds, Way, Whose, address, plays,
};

type Engine<'r, 'p, 'id, S, C, Q, W> = EngineOfAccessPoint<
    'r,
    'id,
    ChipPort<'p, 'id>,
    OneRate,
    PEERS,
    CLIENTS,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    LaneTickets<S, C, Q, W, CLIENTS>,
>;
type OfAccessPoint<'r, 'p, 'id> =
    Part<'r, 'id, ChipPort<'p, 'id>, AccessPoint, OneRate, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>;

/// A header of the client's to the access point, whose third address is `to`.
fn header(from: u8, control: [u8; 2], to: [u8; 6], number: u16) -> Vec<u8> {
    let mut frame = vec![control[0], control[1], 0, 0];
    for address in [ACCESS_POINT, client_address(from), to] {
        frame.extend(address);
    }
    frame.extend((number << 4).to_le_bytes());
    frame
}

const fn client_address(client: u8) -> [u8; 6] {
    [2, 0, 0, 0, 1, client]
}

/// The highest HT rate of 20 MHz.
const HT: HtRate = {
    let Some(mcs) = HtMcs::new(7) else {
        panic!("MCS 7");
    };
    match HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Short) {
        Some(rate) => rate,
        None => panic!("HT has 20 MHz"),
    }
};

/// The access point's radio, with its clients.
struct OfAnAccessPoint;
impl Whose for OfAnAccessPoint {
    const OWN: [u8; 6] = ACCESS_POINT;
    fn station(of: u8) -> ([u8; 6], [u8; 4]) {
        (client_address(of), [192, 0, 2, 2 + of])
    }
    fn frame(from: u8, to: [u8; 6], sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
        // QoS Data to the distribution system.
        let mut frame = header(from, [0x88, 0x01], to, sequence);
        frame.extend([0, 0]);
        frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend(ether_type.octets());
        frame.extend(msdu);
        frame
    }
    fn addba(from: u8) -> Vec<u8> {
        let mut frame = header(from, [0xd0, 0x00], ACCESS_POINT, 0);
        let Some(first) = SequenceNumber::new(1) else {
            panic!("a sequence number");
        };
        frame.extend(encode_addba_request(
            DialogToken::new(5),
            Tid::constant::<0>(),
            BlockAckWindow::constant::<{ WINDOW as u16 }>(),
            BlockAckTimeout::NEVER,
            AmsduSupport::NotSupported,
            first,
        ));
        frame
    }
    fn power(from: u8, power: Power, of: u16) -> Vec<u8> {
        // QoS Null to the distribution system, each of its own number.
        let (sleeps, last) = match power {
            Power::Sleeps => (0x10, 0),
            Power::Wakes => (0, 1),
        };
        let mut frame = header(from, [0xc8, 0x01 | sleeps], ACCESS_POINT, 2 * of + last);
        frame.extend([0, 0]);
        frame
    }
}

type OfTheLife<'id> = (
    Stopped<'id>,
    StopRight<'id>,
    InterfaceRights<'id, AccessPoint, CLIENTS, GROUPS, AGREEMENTS>,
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
    with_local_network(|right| {
        let all = pin!(generation(async |radio| {
            generation(async |bss| {
                generation(async |clients| {
                    generation(async |queries| {
                        generation(async |watches| {
                            generation(async |units| {
                                access_point(
                                    right,
                                    port,
                                    life,
                                    (session, channel),
                                    (radio, units),
                                    (bss, clients, queries, watches),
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
        }));
        let _ = all.poll(&mut Context::from_waker(Waker::noop()));
    });
    over()
}

fn access_point<'id, B: Brand, R, U, S, C, Q, W>(
    right: NetworkClaim<B>,
    port: &mut ChipPort<'_, 'id>,
    (stopped, release, rights, gate): OfTheLife<'id>,
    (mut session, channel): (Session<'_>, SupportedChannel<Caps>),
    grants: (Grant<R>, Grant<U>),
    of_the_role: (Grant<S>, Grant<C>, Grant<Q>, Grant<W>),
    (way, linked): (Way, u8),
) {
    // The network's memory lives as long as what it borrows of this frame.
    let lanes: &mut NetLanes<'_, B> = Box::leak(Box::new(Lanes::new(
        OfNetwork(AtomicWaker::new()),
        OfNetwork(AtomicWaker::new()),
        OfRadio,
        OfRadio,
        OfRadio,
        OfRadio,
    )));
    let (radio, net): (&mut NetRadio<'_, B>, &mut NetPort<'_, B>) = lanes.split(
        Box::leak(Box::new(Marks::new())),
        (
            Box::leak(Box::new(MaybeUninit::uninit())),
            Box::leak(Box::new(MaybeUninit::uninit())),
        ),
        Between::AccessPoint,
    );
    let now = Cell::new(Instant::from_micros(1));
    let mut room = Box::new(MaybeUninit::uninit());
    let mut fragments = [const { FragmentContext::new() }; 3];
    let mut engine: Occupied<'_, Engine<'_, '_, '_, S, C, Q, W>> = Engine::place(
        &mut room,
        (Gathers::SHARES, LENDING),
        RECEIVE,
        (
            address(ACCESS_POINT),
            InterfacePolicy {
                bss: BssData::unknown(),
                rts: RtsThreshold::Off,
                agreements: AGREED,
                rates: PhyRate::Ht(HT),
            },
        ),
        rights,
        gate,
        &mut fragments,
    );
    let mut lanes = (Circulation::new(), Circulation::new());
    let mut role = (
        Circulation::new(),
        Circulation::new(),
        Circulation::new(),
        Circulation::new(),
    );
    let radio_ends = lanes.0.split(grants.0);
    let unit_ends = lanes.1.split(grants.1);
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
    let clients = role.1.split(of_the_role.1);
    let mut telling = clients.send;
    let watches = role.3.split(of_the_role.3);
    let mut watching = watches.send;
    let mut role_lane = access_point::RadioEnd {
        bss: ends!(role.0, of_the_role.0),
        clients: access_point::Receives {
            commands: clients.receive,
            ends: clients.raise,
        },
        queries: ends!(role.2, of_the_role.2),
        watches: access_point::Receives {
            commands: watches.receive,
            ends: watches.raise,
        },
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
    let mut net_radio = Joined(radio);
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
                (Joined<'_, '_, B>, (), Up<'_, U, _, _, PEERS, HEARD>, NoDraw),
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
    let Some(mut data) = engine.interface::<OfAccessPoint<'_, '_, '_>>() else {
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
    for client in 0..linked {
        let (Some(mut data), Ok(at)) = (engine.access_point(), Index::new(usize::from(client)))
        else {
            panic!("the data flows, and it is a client of the fifteen");
        };
        let at = Client::of_index(at);
        let PeerPlace::Free(place) = data.client(at) else {
            panic!("no client is there");
        };
        let Some(peer) = OneRate::peer() else {
            panic!("a rate");
        };
        let link = ClientLink {
            link: PeerLink {
                ends: DataLinkEnds::to_client(
                    address(client_address(client)),
                    address(ACCESS_POINT),
                    PeerQos::Qos,
                ),
                retry: Some(AggregateRetry { attempts: 2 }),
                ht: Some(HtLimits {
                    spacing: MinimumMpduStartSpacing::NoRestriction,
                    max_length: PsduOctets::new(65_535),
                }),
                windows: [None; 8],
                management: FrameProtection::Unprotected,
                sleeps: Duration::ZERO,
            },
            rates: LinkRates {
                peer,
                metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
            },
        };
        let _ = place.link(link, Carrying::Carrying, &mut turn!());
        let PeerPlace::Linked(mut linked) = data.client(at) else {
            panic!("the client is linked");
        };
        let NamePlace::Unnamed(tids) = linked.naming() else {
            panic!("no TID is named");
        };
        if tids.name(WmmUserPriority::UP0, &mut turn!()).is_err() {
            panic!("a link with QoS has TIDs");
        }
        // Its agreement begins by the controller's word, below.
        if let Way::Timed(..) = way {
            continue;
        }
        let NamePlace::Named(tid) = linked.naming() else {
            panic!("nothing of the TID is on its way");
        };
        let _ = tid.tx_agreement(BlockAckWindow::constant::<{ CHAIN as u16 }>(), &mut turn!());
    }
    if let Way::Timed(..) = way {
        let Some(after) = BlockAckTimeout::from_bytes([0xff; 2]).after() else {
            panic!("it is a time");
        };
        let agreed = Agreed::Window(
            BlockAckWindow::constant::<{ CHAIN as u16 }>(),
            Idleness::After(after),
        );
        let clients = Index::every().zip(clients.tickets);
        for (client, ticket) in clients.take(usize::from(linked)) {
            let word = ClientWord::Agreement(WmmUserPriority::UP0, agreed);
            telling.send(ticket, (Client::of_index(client), word));
        }
    }
    if let Way::Watched(..) | Way::Timed(..) = way {
        for (client, ticket) in Index::every()
            .zip(watches.tickets)
            .take(usize::from(linked))
        {
            let word = WatchWord {
                of: Priorities::ALL,
            };
            watching.send(ticket, (Client::of_index(client), word));
        }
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
    let mut cut = Cut {
        port: net,
        level: &level,
        meanwhile: &meanwhile,
    };
    let terms = Ipv4::new(
        Ipv4Address::new(OUR_IP),
        PrefixLength::constant::<24>(),
        None,
    )
    .ok()
    .zip(LeaseTime::from_secs(3_600))
    .and_then(|(own, lease)| {
        // The image's table, whose first address lies behind those of the cases.
        Terms::<16>::new(Serving {
            address: own,
            first: Ipv4Address::new([192, 0, 2, 100]),
            router: Some(Ipv4Address::new(OUR_IP)),
            servers: Servers::of([Ipv4Address::new(OUR_IP)]),
            lease,
            offer: Duration::from_secs(30),
            kept: Duration::from_secs(60),
            declined: Duration::from_secs(600),
            probe: Probe::Never,
            link: Link::WeAloneServe,
        })
        .ok()
    });
    let (Some(terms), Some(age)) = (terms, Age::new(Duration::from_secs(5))) else {
        panic!("the network's numbers fit");
    };
    let table = Box::leak(Box::new(LeaseTable::new(terms)));
    let interface = Interface::serving(
        Eui48::new(ACCESS_POINT),
        ServingMtu::ETHERNET,
        age,
        table.server(),
    );
    plays::<OfAnAccessPoint, _, _, _>(
        (right, interface),
        &mut cut,
        (&level, &meanwhile),
        &now,
        (way, linked),
    );
}

cases! {
    access_point_nothing: Way::Nothing, 1, 1_u16;
    access_point_nothing_with_15_clients: Way::Nothing, 15, 1_u16;
    access_point_received_1: Way::Received(1, 1), 1, 1_u16;
    access_point_received_4_at_once: Way::Received(4, 1), 1, 4_u16;
    access_point_received_8_at_once: Way::Received(8, 1), 1, 8_u16;
    access_point_received_8_with_15_clients: Way::Received(8, 1), 15, 8_u16;
    access_point_received_8_of_two: Way::Received(8, 2), 2, 8_u16;
    access_point_received_8_of_15: Way::Received(8, 15), 15, 8_u16;
    access_point_sent_1: Way::Sent(1, 1), 1, 1_u16;
    access_point_sent_4_at_once: Way::Sent(4, 1), 1, 4_u16;
    access_point_sent_32_at_once: Way::Sent(32, 1), 1, 32_u16;
    access_point_sent_32_with_15_clients: Way::Sent(32, 1), 15, 32_u16;
    access_point_sent_32_to_two_by_turns: Way::Sent(32, 2), 2, 32_u16;
    access_point_sent_32_to_15_by_turns: Way::Sent(32, 15), 15, 32_u16;
    access_point_sent_32_to_15_watched: Way::Watched(32, 15), 15, 32_u16;
    access_point_sent_32_to_15_of_a_time: Way::Timed(32, 15), 15, 32_u16;
    access_point_sent_32_to_8_beside_7_asleep: Way::Beside(32, 8), 15, 32_u16;
    access_point_sent_32_more: Way::Kept(32), 1, 32_u16;
    access_point_sent_8_to_a_sleeper: Way::Asleep(8), 1, 8_u16;
    access_point_relayed_by_a_program: Way::Relayed, 2, 1_u16;
    access_point_received_for_another_client: Way::ForAnother, 2, 1_u16;
}

/// No more than a program's socket holds unread.
const RECEIVED: Axis = Axis::of(frames, DATAGRAMS, &[1, 4, 8, 32]);
const SENT: Axis = Axis::of(frames, CHAIN, &[1, 4, 8, 32]);

grows! {
    access_point_nothing_to_do: of_clients(CLIENTS), Axis::NONE => |clients, _| (Way::Nothing, clients as u8);
    access_point_received_from_one: of_clients(CLIENTS), RECEIVED
        => |clients, frames| (Way::Received(frames as u16, 1), clients as u8);
    access_point_received_by_turns: of_clients(CLIENTS), RECEIVED
        => |clients, frames| (Way::Received(frames as u16, clients as u8), clients as u8);
    access_point_sent_to_one: of_clients(CLIENTS), SENT
        => |clients, frames| (Way::Sent(frames as u16, 1), clients as u8);
    access_point_sent_by_turns: of_clients(CLIENTS), SENT
        => |clients, frames| (Way::Sent(frames as u16, clients as u8), clients as u8);
}
