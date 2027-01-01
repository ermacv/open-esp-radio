//! The cases of a station on one hart: a program with a socket, the network's service, the bridge, the engine of a
//! station and the chip's port, whole. The data's level is the product's own ([`level::serve`]): the wait, what came, the
//! commands, the installation's machine and the ends stand in the count with the data's turn. Not in it are the entry of
//! its line and the timer's registers, and a rate control of one rate stands for the family's.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Waker};

use crate::port::Nobody;
use oer_hil_plan::radio::DATAGRAMS;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_power::Dbm;
use oer_protocols_bridges_ieee80211_ethernet::{Interface as Between, Lanes, Marks};
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceProtection, InterfaceRights, LinkMetric, PhyRate, ReceiveRule as Rule, Station,
    StationReceive, SupportedFilter, TransmitGate,
};
use oer_protocols_ieee80211_contracts_lower_mac::{StopRight, Stopped, SupportedChannel};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, EngineOfStation, FragmentContext, InterfacePolicy, NamePlace, NewLink, Part,
    PeerPlace, ReceiveRule, StationLink, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::UnitDesk;
use oer_protocols_ieee80211_core_datapath::plane::{BssData, HtLimits, LinkRates, PeerLink};
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioCommand, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::heard::RadioUnits;
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, Around, Up};
use oer_protocols_ieee80211_runtime::{radio, station};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::data::{DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtMcs, HtRate, PpduBandwidth};
use oer_protocols_ieee80211_wire::qos::{Tid, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_network_core::{
    Age, Brand, Interface, Ipv4, Mtu, NetworkClaim, PrefixLength, with_local_network,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_soc_espressif_esp32s31_ieee80211::{
    CHAIN, Gathering as _, Gathers, HEARD, HEARD_SHARES, LENDING, LENT, MPDU, MSDU, RECEIVE,
    STAGING, WINDOW,
};

use crate::port::{Caps, ChipPort};
use crate::radio::Session;
use crate::role::{ACCESS_POINT, AGREED, AGREEMENTS, BUFFERS, GROUPS, PEERS, STATION};
use crate::says::{Axis, asked, cases, frames, grows, over};
use crate::whole::{
    Cut, Joined, Moves, NetLanes, NetPort, NetRadio, NoDraw, OUR_IP, OfNetwork, OfRadio, Power,
    Rounds, Way, Whose, address, plays,
};

type Engine<'r, 'p, 'id, T> = EngineOfStation<
    'r,
    'id,
    ChipPort<'p, 'id>,
    OneRate,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    station::StationTicket<T>,
>;
type OfStation<'r, 'p, 'id> =
    Part<'r, 'id, ChipPort<'p, 'id>, Station, OneRate, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>;
/// A frame of the access point's, numbered `sequence` of TID 0, with `msdu` of `ether_type`.
fn from_access_point(sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
    // QoS Data from the distribution system.
    let mut frame = vec![0x88, 0x02, 0, 0];
    for address in [STATION, ACCESS_POINT, ACCESS_POINT] {
        frame.extend(address);
    }
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0, 0]);
    frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
    frame.extend(ether_type.octets());
    frame.extend(msdu);
    frame
}

/// Its request for an agreement of TID 0 from the number 1 on.
fn addba() -> Vec<u8> {
    let mut frame = vec![0xd0, 0x00, 0, 0];
    for address in [STATION, ACCESS_POINT, ACCESS_POINT] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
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

/// An HT rate at which a whole chain of whole frames lasts 3 ms.
const HT: HtRate = {
    let Some(mcs) = HtMcs::new(7) else {
        panic!("MCS 7");
    };
    match HtRate::new(mcs, PpduBandwidth::Mhz40, HtGuardInterval::Short) {
        Some(rate) => rate,
        None => panic!("HT has 40 MHz"),
    }
};

/// The station's radio, whose one station is the access point.
struct OfAStation;
impl Whose for OfAStation {
    const OWN: [u8; 6] = STATION;
    fn station(_: u8) -> ([u8; 6], [u8; 4]) {
        (ACCESS_POINT, [192, 0, 2, 2])
    }
    fn frame(_: u8, _: [u8; 6], sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
        from_access_point(sequence, ether_type, msdu)
    }
    fn addba(_: u8) -> Vec<u8> {
        addba()
    }
    fn power(_: u8, _: Power, _: u16) -> Vec<u8> {
        panic!("an access point does not sleep")
    }
}

type OfTheLife<'id> = (
    Stopped<'id>,
    StopRight<'id>,
    InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>,
    TransmitGate<'id>,
);

/// The case that the evaluator asks for.
pub(crate) fn run<'id>(
    port: &mut ChipPort<'_, 'id>,
    life: OfTheLife<'id>,
    session: Session<'_>,
    channel: SupportedChannel<Caps>,
) -> ! {
    let (way, _) = asked(&WAYS, &GROWS, &MAKES);
    with_local_network(|right| {
        let all = pin!(generation(async |radio| {
            generation(async |of_station| {
                generation(async |units| {
                    station(
                        right,
                        port,
                        life,
                        session,
                        channel,
                        (radio, of_station, units),
                        way,
                    );
                })
                .await
            })
            .await
        }));
        let _ = all.poll(&mut Context::from_waker(Waker::noop()));
    });
    over()
}

fn station<'id, B: Brand, R, S, U>(
    right: NetworkClaim<B>,
    port: &mut ChipPort<'_, 'id>,
    (stopped, release, rights, gate): OfTheLife<'id>,
    mut session: Session<'_>,
    channel: SupportedChannel<Caps>,
    grants: (Grant<R>, Grant<S>, Grant<U>),
    way: Way,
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
        Between::Station,
    );
    let now = Cell::new(Instant::from_micros(1));
    let mut room = Box::new(MaybeUninit::uninit());
    let mut fragments = [const { FragmentContext::new() }; 3];
    let mut engine: Occupied<'_, Engine<'_, '_, '_, S>> = Engine::place(
        &mut room,
        (Gathers::SHARES, LENDING),
        RECEIVE,
        (
            address(STATION),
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
    let mut lanes = (Circulation::new(), Circulation::new(), Circulation::new());
    let radio_ends = lanes.0.split(grants.0);
    let station_ends = lanes.1.split(grants.1);
    let unit_ends = lanes.2.split(grants.2);
    let mut radio_lane = radio::RadioEnd {
        commands: radio_ends.receive,
        ends: radio_ends.raise,
    };
    let mut controller = radio::ControllerEnd {
        commands: radio_ends.send,
        ends: radio_ends.take,
    };
    let mut station_lane = station::RadioEnd {
        commands: station_ends.receive,
        ends: station_ends.raise,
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
                &mut station_lane,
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
    let (Some(bssid), Some(filter)) = (
        Bssid::new(address(ACCESS_POINT)),
        SupportedFilter::new(Rule::BSS_MEMBER),
    ) else {
        panic!("the access point has an address, and the model filters so");
    };
    let Some(mut data) = engine.interface::<OfStation<'_, '_, '_>>() else {
        panic!("the data flows");
    };
    let ReceiveRule::Off(off) = data.rule() else {
        panic!("no rule is set");
    };
    let Some(network) =
        oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(address(ACCESS_POINT))
    else {
        panic!("the access point has a BSSID");
    };
    off.set(
        &StationReceive::Bss { network, filter },
        InterfaceProtection::Open,
        &mut *port,
    );
    let PeerPlace::Free(place) = data.access_point() else {
        panic!("no link is there");
    };
    let Some(peer) = OneRate::peer() else {
        panic!("a rate");
    };
    let link = StationLink {
        bss: BssData::unknown(),
        rates: LinkRates {
            peer,
            metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
        },
        link: NewLink {
            data: PeerLink {
                ends: DataLinkEnds::to_access_point(
                    OwnAddress::new(address(STATION)),
                    bssid,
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
            first: SequenceNumber::ZERO,
        },
    };
    let _ = place.link(link, Carrying::Carrying, &mut turn!());
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the access point is linked");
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
    let (Ok(ipv4), Some(age)) = (
        Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        ),
        Age::new(Duration::from_secs(5)),
    ) else {
        panic!("the network's numbers fit");
    };
    let interface: Interface = Interface::new(Eui48::new(STATION), ipv4, Mtu::ETHERNET, age);
    plays::<OfAStation, _, _, _>(
        (right, interface),
        &mut cut,
        (&level, &meanwhile),
        &now,
        (way, 1),
    );
}

/// Three more than the staging has places for, which the ring keeps.
const PAST_THE_STAGING: u16 = STAGING as u16 + 3;
/// Three interrupts' of the largest image, and no more than an agreement's window.
const WITHIN_A_WINDOW: u16 = if WINDOW < 24 { WINDOW as u16 } else { 24 };

cases! {
    station_nothing: Way::Nothing, 1, 1_u16;
    station_received_1: Way::Received(1, 1), 1, 1_u16;
    station_received_4_at_once: Way::Received(4, 1), 1, 4_u16;
    station_received_8_at_once: Way::Received(8, 1), 1, 8_u16;
    station_received_8_and_8_meanwhile: Way::Meanwhile(8), 1, 16_u16;
    station_received_n_behind: Way::Behind(PAST_THE_STAGING), 1, PAST_THE_STAGING;
    station_received_n_behind_: Way::Behind(WITHIN_A_WINDOW), 1, WITHIN_A_WINDOW;
    station_received_n_behind_a_hole: Way::Hole(WITHIN_A_WINDOW), 1, WITHIN_A_WINDOW;
    station_sent_1: Way::Sent(1, 1), 1, 1_u16;
    station_sent_4_at_once: Way::Sent(4, 1), 1, 4_u16;
    station_sent_n_at_once: Way::Sent(CHAIN as u16, 1), 1, CHAIN;
    station_sent_n_more: Way::Kept(CHAIN as u16), 1, CHAIN;
}

grows! {
    station_received: Axis::NONE, Axis::of(frames, DATAGRAMS, &[1, 4, 8, 32])
        => |_, frames| (Way::Received(frames as u16, 1), 1);
    station_sent: Axis::NONE, Axis::of(frames, CHAIN, &[1, 4, 8, 32])
        => |_, frames| (Way::Sent(frames as u16, 1), 1);
}
