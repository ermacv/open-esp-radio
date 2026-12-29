//! The cases: the engine of an access point over the chip's port, with a network that is played by hand. What
//! the air and the MAC do is said to the evaluator, each by a call of an empty function by its name.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::mem::MaybeUninit;
use core::task::{Context, Waker};

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, GateNow, InterfaceProtection, InterfaceRights, LinkMetric,
    PhyRate, ReceiveRule as Rule, Running, SupportedFilter, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, Client, EngineData, EngineOfAccessPoint, FragmentContext, InterfacePolicy, Lending,
    NamePlace, Part, PeerPlace, ReceivePolicy, ReceiveRule, Rest, Turn, TwoShares,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::plane::{
    BssData, ClientLink, HtLimits, LinkRates, PeerLink,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::power::Dbm;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::port::{AGREEMENTS, BUFFERS, ChipPort, GROUPS, MPDU, PortLent, PortRoom, STAGING};

#[path = "../../program/src/cases/around.rs"]
mod around;
use around::{
    BEHIND, CLIENTS, Controller, Does, Network, NoDraw, PAYLOAD, SHORT, TOGETHER, TYPE, address,
    client_address,
};
pub(crate) use around::{OWN, PEERS};

const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The other interface's, which nobody has here.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];
/// The buffers that are out at once, and a section's: the product's.
const LENT: usize = 36;
const LENDING: Lending = Lending {
    section: 32,
    left_free: 4,
};
/// An HT rate that aggregates go at.
const HT: HtRate = {
    let Some(mcs) = HtMcs::new(6) else {
        panic!("MCS 6");
    };
    match HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal) {
        Some(rate) => rate,
        None => panic!("HT has 20 MHz"),
    }
};
const WINDOW: usize = STAGING - 1;
/// The frames before the count begins, and those that are counted.
const WARM: u16 = 40;
const COUNTED: u16 = 32;

type Engine<'r, 'p, 'id> = EngineOfAccessPoint<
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
>;
type OfAccessPoint<'r, 'p, 'id> =
    Part<'r, 'id, ChipPort<'p, 'id>, AccessPoint, OneRate, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>;
type Section<'t, 'p, 'id> = Turn<'t, ChipPort<'p, 'id>, (Network, (), Controller, NoDraw)>;

/// The count begins and ends here: 1 a frame's begin, 2 its end. The evaluator reads the number.
#[inline(never)]
pub(crate) fn mark(of: u32) {
    core::hint::black_box(of);
}

/// The case to run. The evaluator answers in its place.
#[inline(never)]
pub(crate) fn chosen() -> u32 {
    core::hint::black_box(0)
}

/// The case is over. The evaluator ends here.
#[inline(never)]
pub(crate) fn over() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// `frame` lands: the evaluator has the MAC write it behind its receive header, and enters the MAC's handler.
#[inline(never)]
fn lands(frame: &[u8]) {
    core::hint::black_box(frame);
}

/// A frame of `client`'s to `to`, numbered `sequence`.
fn from_client(client: u8, to: [u8; 6], sequence: u16, payload: usize) -> Vec<u8> {
    let mut frame = Vec::with_capacity(34 + payload);
    // QoS Data to the distribution system.
    frame.extend([0x88, 0x01, 0, 0]);
    for address in [OWN, client_address(client), to] {
        frame.extend(address);
    }
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0, 0]);
    frame.extend(TYPE);
    frame.resize(34 + payload, 5);
    frame
}

/// The air takes what is published, and it is acknowledged: the evaluator has the MAC end it, and enters its
/// handler.
#[inline(never)]
fn airs() {
    core::hint::black_box(());
}

/// What one frame of a case is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Way {
    /// A pass that finds nothing.
    Nothing,
    Received,
    Sent,
    /// [`TOGETHER`] frames of the network's in one aggregate.
    SentTogether,
}

pub(crate) fn run<'id>(
    port: &mut ChipPort<'_, 'id>,
    (data, gate): (
        InterfaceRights<'id, AccessPoint, CLIENTS, GROUPS, AGREEMENTS>,
        TransmitGate<'id>,
    ),
    running: Running<'id>,
) -> ! {
    let (way, linked) = match chosen() {
        0 => (Way::Nothing, 1),
        1 => (Way::Received, 1),
        2 => (Way::Received, 15),
        3 => (Way::Sent, 2),
        4 => (Way::Sent, 15),
        5 => (Way::SentTogether, 2),
        _ => (Way::SentTogether, 15),
    };
    let mut now = Instant::from_micros(1);
    let mut cx = Context::from_waker(Waker::noop());
    let mut room = Box::new(MaybeUninit::uninit());
    let mut fragments = [const { FragmentContext::new() }; 3];
    let mut engine: oer_portable_memory_placement::Occupied<'_, Engine<'_, '_, '_>> = Engine::place(
        &mut room,
        (TwoShares, LENDING),
        ReceivePolicy {
            late: Duration::from_millis(10),
            first: Duration::from_millis(60),
            gap: NonZeroDuration::constant::<100_000>(),
            reassembly: Duration::from_millis(500),
        },
        (
            address(OWN),
            InterfacePolicy {
                bss: BssData::unknown(),
                rts: RtsThreshold::Off,
                agreements: BankShare::new(AGREEMENTS as u8),
                rates: if way == Way::SentTogether {
                    PhyRate::Ht(HT)
                } else {
                    PhyRate::Legacy(LegacyRate::Ofdm24M)
                },
            },
        ),
        data,
        gate,
        &mut fragments,
    );
    let mut network = Network {
        does: Does::Reads,
        peers: [None; CLIENTS],
        raised: QueueSet::EMPTY,
        own: 0,
        octets: if way == Way::SentTogether {
            SHORT
        } else {
            PAYLOAD
        },
        held: VecDeque::new(),
        answers: VecDeque::new(),
        heard: 0,
    };
    let mut told = Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>()));
    macro_rules! turn {
        () => {
            Section {
                port: &mut *port,
                network: &mut network,
                events: &mut (),
                told: &mut told,
                draws: &mut NoDraw,
                now,
            }
        };
    }
    /// The level's turns until nothing is left.
    macro_rules! passes {
        () => {
            let mut owed = Rest::Event;
            loop {
                let came = Came::poll(&mut *port, &mut network, &mut cx, now);
                if came.is_empty() && owed == Rest::Event {
                    break;
                }
                if came.port.needs_stop.is_raised() {
                    panic!("the port asks for its stop");
                }
                owed = data::turn(&mut engine, owed, came, &mut turn!());
            }
        };
    }
    let EngineData::Rested(rested) = engine.data() else {
        panic!("the data rests");
    };
    let ((), _) = rested
        .flows(&running)
        .interface::<OfAccessPoint<'_, '_, '_>>()
        .gate(&mut turn!(), |gate, port| {
            let GateNow::Shut(shut) = gate else {
                panic!("the gate is shut");
            };
            let _open = shut.open(port, &running);
        });
    let Some(mut data) = engine.interface::<OfAccessPoint<'_, '_, '_>>() else {
        panic!("the data flows");
    };
    let ReceiveRule::Off(off) = data.rule() else {
        panic!("no rule is set");
    };
    let Some(filter) = SupportedFilter::new(Rule::BSS_MEMBER) else {
        panic!("the model filters so");
    };
    off.set(
        &AccessPointReceive { filter },
        InterfaceProtection::Open,
        &mut *port,
    );
    for client in 0..linked {
        let Some(mut data) = engine.access_point() else {
            panic!("the data flows");
        };
        let Ok(at) = Index::new(usize::from(client)) else {
            panic!("a client of the fifteen");
        };
        let PeerPlace::Free(place) = data.client(Client::of_index(at)) else {
            panic!("no client is there");
        };
        let Some(peer) = OneRate::peer() else {
            panic!("a rate");
        };
        let link = ClientLink {
            link: PeerLink {
                ends: DataLinkEnds::to_client(
                    address(client_address(client)),
                    address(OWN),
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
    }
    if way == Way::SentTogether {
        let Some(mut data) = engine.access_point() else {
            panic!("the data flows");
        };
        let PeerPlace::Linked(mut second) = data.client(Client::of_index(Index::constant::<1>()))
        else {
            panic!("the second client is linked");
        };
        let NamePlace::Unnamed(tids) = second.naming() else {
            panic!("no TID is named");
        };
        if tids.name(WmmUserPriority::UP0, &mut turn!()).is_err() {
            panic!("a link with QoS has TIDs");
        }
        let NamePlace::Named(tid) = second.naming() else {
            panic!("nothing of the TID is on its way");
        };
        let _ = tid.tx_agreement(BlockAckWindow::constant::<32>(), &mut turn!());
    }
    for number in 1..=WARM + COUNTED {
        now = now.saturating_add(Duration::from_millis(1));
        let frame = from_client(0, BEHIND, number, PAYLOAD);
        if number > WARM {
            mark(1);
        }
        match way {
            Way::Nothing => {
                let _ = engine.round(&mut turn!());
            }
            Way::Received => {
                lands(&frame);
                passes!();
            }
            Way::Sent | Way::SentTogether => {
                network.own += if way == Way::Sent { 1 } else { TOGETHER };
                network.raises(1);
                passes!();
                airs();
                passes!();
            }
        }
        if number > WARM {
            mark(2);
        }
    }
    let received = match way {
        Way::Received => u32::from(WARM + COUNTED),
        Way::Nothing | Way::Sent | Way::SentTogether => 0,
    };
    if network.heard != received || network.own != 0 {
        panic!("a frame went another way");
    }
    over()
}

/// The cases' names, by functions that nobody calls, in the order of [`run`]'s; `$together` frames of each lie between
/// two marks.
macro_rules! cases {
    ($($number:literal $name:ident: $together:expr;)*) => {
        $(#[inline(never)]
        fn $name() {
            core::hint::black_box($number);
        })*

        // USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
        #[used]
        static CASES: [fn(); [$($number),*].len()] = [$($name),*];
        /// The frames of each case between two marks.
        // USED-BY: `oer-tools-test-passes-count`, as the table above.
        #[used]
        static FRAMES: [u32; [$($number),*].len()] = [$($together as u32),*];
    };
}

cases! {
    0 nothing_with_1_client: 1_u16;
    1 received_with_1_client: 1_u16;
    2 received_with_15_clients: 1_u16;
    3 sent_with_2_clients: 1_u16;
    4 sent_with_15_clients: 1_u16;
    5 sent_together_with_2_clients: TOGETHER;
    6 sent_together_with_15_clients: TOGETHER;
}
