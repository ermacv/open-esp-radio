//! The cases: the engine of an access point over the chip's port, with a network that the program names. What
//! the air and the MAC do is said to the evaluator, each by a call of an empty function by its name.

use alloc::boxed::Box;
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
use oer_protocols_ieee80211_core_datapath::network::{Receives, Sends};
use oer_protocols_ieee80211_core_datapath::plane::{
    BssData, ClientLink, HtLimits, LinkRates, PeerLink,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkWake};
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

#[allow(dead_code, reason = "each of the two programs has cases of its own")]
#[path = "../../program/src/cases/around.rs"]
pub(crate) mod around;
use around::{
    BEHIND, CLIENTS, Controller, NoDraw, PAYLOAD, SHORT, Takes, addba_of_first, address,
    client_address, from_client,
};
pub(crate) use around::{OWN, PEERS};

pub(crate) const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The other interface's, which nobody has here.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];
/// The buffers that are out at once, and a section's: the product's.
pub(crate) const LENT: usize = 36;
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
pub(crate) const WINDOW: usize = STAGING - 1;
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
type Section<'t, 'p, 'id, N> = Turn<'t, ChipPort<'p, 'id>, (N, (), Controller, NoDraw)>;

/// The network of a case: what the engine calls, and what the case does with it.
pub(crate) trait Played:
    Receives<PortLent, PEERS> + Sends<PortRoom, PEERS, MSDU> + NetworkWake
{
    /// So many frames wait for the second client.
    fn waits(&mut self, frames: u16);
    /// A turn of the network's own, where it has one: whether it did anything.
    fn turns(&mut self) -> bool {
        false
    }
    /// Whether it takes what comes, from here on. Behind the bridge that is the bridge's to say.
    fn takes(&mut self, _: Takes) {}
    /// The oldest of the units that it keeps goes home, unless it is the last.
    fn lets_go(&mut self) {}
    fn heard(&self) -> u32;
    /// Whether nothing is left to send.
    fn is_done(&self) -> bool;
}

/// The evaluator reads the number: 1 a go begins, 2 it ends, 3 a round of the level; over the bridge 4 a wake
/// of the radio's level and 5 one of the network, 6 the network's own turn begins and 7 it ends.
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

/// `frame` lands: the evaluator has the MAC write it behind its receive header.
#[inline(never)]
fn lands(frame: &[u8]) {
    core::hint::black_box(frame);
}

/// The MAC interrupts for what landed or ended: the evaluator enters its handler.
#[inline(never)]
fn interrupts() {
    core::hint::black_box(());
}

/// The air takes what is published, and it is acknowledged: the evaluator has the MAC end it.
#[inline(never)]
fn airs() {
    core::hint::black_box(());
}

/// What one frame of a case is.
#[derive(Clone, Copy, Eq, PartialEq)]
#[allow(dead_code, reason = "each of the two programs has ways of its own")]
pub(crate) enum Way {
    /// A pass that finds nothing.
    Nothing,
    /// So many frames of the first client's agreement, which one interrupt tells of.
    Received(u16),
    /// A frame whose unit the network lets go behind the next one's landing.
    HomeLate,
    /// A frame that finds the network without room, which it has behind it.
    Behind,
    /// From the first client to the second, through the network.
    Relayed,
    Sent,
    /// So many frames of the network's, in one aggregate.
    SentTogether(u16),
}

/// The case that the evaluator asks for, of `ways`.
pub(crate) fn asked(ways: &[(Way, u8)]) -> (Way, u8) {
    let way = usize::try_from(chosen())
        .ok()
        .and_then(|at| ways.get(at).copied());
    let Some(way) = way else {
        panic!("the evaluator names a case");
    };
    way
}

impl Way {
    /// The octets of a payload that the network sends.
    pub(crate) const fn octets(self) -> usize {
        match self {
            Self::SentTogether(_) => SHORT,
            Self::Nothing
            | Self::Received(_)
            | Self::HomeLate
            | Self::Behind
            | Self::Relayed
            | Self::Sent => PAYLOAD,
        }
    }
}

/// A case, `way` with so many clients linked, over `network`.
pub(crate) fn play<'id, N: Played>(
    port: &mut ChipPort<'_, 'id>,
    (data, gate): (
        InterfaceRights<'id, AccessPoint, CLIENTS, GROUPS, AGREEMENTS>,
        TransmitGate<'id>,
    ),
    running: Running<'id>,
    network: &mut N,
    (way, linked): (Way, u8),
) -> ! {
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
                rates: if let Way::SentTogether(_) = way {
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
    let mut told = Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>()));
    macro_rules! turn {
        () => {
            Section {
                port: &mut *port,
                network: &mut *network,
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
                let came = Came::poll(&mut *port, &mut *network, &mut cx, now);
                if came.is_empty() && owed == Rest::Event {
                    mark(6);
                    let did = network.turns();
                    mark(7);
                    if did {
                        continue;
                    }
                    break;
                }
                if came.port.needs_stop.is_raised() {
                    panic!("the port asks for its stop");
                }
                mark(3);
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
    if let Way::SentTogether(_) = way {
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
    if matches!(way, Way::Received(_)) {
        lands(&addba_of_first());
        interrupts();
        passes!();
        airs();
        interrupts();
        passes!();
    }
    // The links are read behind the bridge.
    passes!();
    let together = match way {
        Way::Received(together) | Way::SentTogether(together) => together,
        _ => 1,
    };
    for number in 1..=WARM + COUNTED {
        now = now.saturating_add(Duration::from_millis(1));
        let to = if way == Way::Relayed {
            client_address(1)
        } else {
            BEHIND
        };
        let frames: Vec<_> = (1..=together)
            .map(|at| from_client(0, to, (number - 1) * together + at, PAYLOAD))
            .collect();
        if way == Way::Behind {
            network.takes(Takes::Nothing);
        }
        if number > WARM {
            mark(1);
        }
        match way {
            Way::Nothing => {
                let _ = engine.round(&mut turn!());
            }
            Way::Received(_) => {
                for frame in &frames {
                    lands(frame);
                }
                interrupts();
                passes!();
            }
            Way::HomeLate => {
                lands(&frames[0]);
                interrupts();
                passes!();
                // The one before it comes home, which wakes the port.
                network.lets_go();
                passes!();
            }
            Way::Behind => {
                lands(&frames[0]);
                interrupts();
                passes!();
                network.takes(Takes::Again);
                passes!();
            }
            Way::Relayed => {
                lands(&frames[0]);
                interrupts();
                passes!();
                airs();
                interrupts();
                passes!();
            }
            Way::Sent | Way::SentTogether(_) => {
                network.waits(together);
                passes!();
                airs();
                interrupts();
                passes!();
            }
        }
        if number > WARM {
            mark(2);
        }
    }
    let received = match way {
        Way::Received(_) | Way::HomeLate | Way::Behind | Way::Relayed => {
            u32::from(WARM + COUNTED) * u32::from(together)
        }
        Way::Nothing | Way::Sent | Way::SentTogether(_) => 0,
    };
    if network.heard() != received || !network.is_done() {
        panic!("a frame went another way");
    }
    over()
}

/// The cases by the names of functions that nobody calls, each with its way and the clients that are linked;
/// `$together` frames of each lie between two marks.
macro_rules! cases {
    ($($name:ident: $way:expr, $linked:literal, $together:expr;)*) => {
        $(#[inline(never)]
        fn $name() {
            core::hint::black_box(stringify!($name));
        })*

        const WAYS: [(Way, u8); [$($linked),*].len()] = [$(($way, $linked)),*];
        // USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
        #[used]
        static CASES: [fn(); WAYS.len()] = [$($name),*];
        /// The frames of each case between two marks.
        // USED-BY: `oer-tools-test-passes-count`, as the table above.
        #[used]
        static FRAMES: [u32; WAYS.len()] = [$($together as u32),*];
    };
}
pub(crate) use cases;
