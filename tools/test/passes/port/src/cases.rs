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
    Part, PeerPlace, ReceivePolicy, ReceiveRule, Rest, Turn, TwoShares,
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
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::power::Dbm;

use crate::port::{AGREEMENTS, BUFFERS, ChipPort, GROUPS, MPDU, PortLent, PortRoom, STAGING};

#[path = "../../program/src/cases/around.rs"]
mod around;
use around::{
    BEHIND, CLIENTS, Controller, Does, Network, NoDraw, PAYLOAD, TYPE, address, client_address,
};
pub(crate) use around::{OWN, PEERS};

/// The cases of an aggregate are to come.
const _: usize = around::SHORT;

const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The other interface's, which nobody has here.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];
/// The buffers that are out at once, and a section's: the product's.
const LENT: usize = 36;
const LENDING: Lending = Lending {
    section: 32,
    left_free: 4,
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

/// What one frame of a case is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Way {
    /// A pass that finds nothing.
    Nothing,
    Received,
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
        _ => (Way::Received, 15),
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
                rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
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
        octets: PAYLOAD,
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
            let mut turns = 0_u32;
            loop {
                let came = Came::poll(&mut *port, &mut network, &mut cx, now);
                if came.is_empty() && owed == Rest::Event {
                    break;
                }
                if came.port.needs_stop.is_raised() {
                    panic!("the port asks for its stop");
                }
                turns += 1;
                if turns > 200 {
                    if came.port.rx.is_raised() {
                        panic!("rx");
                    }
                    if came.port.tx.is_raised() {
                        panic!("tx");
                    }
                    if came.network.sends.is_raised() {
                        panic!("sends");
                    }
                    if owed == Rest::Round {
                        panic!("round");
                    }
                    panic!("else");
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
    for number in 1..=WARM + COUNTED {
        now = now.saturating_add(Duration::from_millis(1));
        if way == Way::Received {
            lands(&from_client(0, BEHIND, number, PAYLOAD));
        }
        if number > WARM {
            mark(1);
        }
        match way {
            Way::Nothing => {
                let _ = engine.round(&mut turn!());
            }
            Way::Received => {
                passes!();
            }
        }
        if number > WARM {
            mark(2);
        }
    }
    let expected = match way {
        Way::Nothing => 0,
        Way::Received => u32::from(WARM + COUNTED),
    };
    if network.heard != expected {
        panic!("a frame went another way");
    }
    over()
}

#[inline(never)]
fn nothing_with_1_client() {
    core::hint::black_box(0);
}
#[inline(never)]
fn received_with_1_client() {
    core::hint::black_box(1);
}
#[inline(never)]
fn received_with_15_clients() {
    core::hint::black_box(2);
}

// USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
#[used]
static CASES: [fn(); 3] = [
    nothing_with_1_client,
    received_with_1_client,
    received_with_15_clients,
];
/// The frames of each case between two marks.
// USED-BY: `oer-tools-test-passes-count`, as the table above.
#[used]
static FRAMES: [u32; 3] = [1; 3];
