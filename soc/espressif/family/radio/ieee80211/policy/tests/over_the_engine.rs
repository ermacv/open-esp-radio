//! The rate controller over the data engine and the model port: a peer's losses and answers reach
//! it as an image's do, a chain at a time through the port, and none is told it by hand.

use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::collections::VecDeque;

use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Length;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::ethernet::HEADER_LEN as ETHERNET;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow, InterfaceProtection, LinkMetric,
    PortPools, RadioPort, RegulatedChannel, RxMetadata, StartPoll, Station, StationReceive,
    SupportedChannel, Width,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, EngineData, EngineOfStation, FragmentContext, InterfacePolicy, NewLink, Part, Peer,
    PeerPlace, ReceivePolicy, ReceiveRule, RoomOf, StationLink, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, Grant, GrantWay, More, OnItsOwnHart, Receives, Room, Sends,
    TakesGrant, TakesNone,
};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, LinkRates, PeerLink};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PeerFormat;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::{NegotiatedLegacyRates, RatePeer};
use oer_protocols_ieee80211_testing_model::{
    Air, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelCaps,
    ModelLent, ModelPort, ModelRoom, StationModel,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::ht_peer_capabilities;
use oer_protocols_ieee80211_wire::phy::DataRate;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_contracts_installation::Mint;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;

type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
type Pace = EspressifRateControl<ModelCaps>;
const WINDOW: usize = MODEL_PLACES - 1;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type Engine<'r, 'id> = EngineOfStation<
    'r,
    'id,
    Port<'id>,
    Pace,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
>;
type StationPart<'r, 'id> = Part<
    'r,
    'id,
    Port<'id>,
    Station,
    Pace,
    1,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
    WINDOW,
>;

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;

fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

/// The network: an MSDU waits always, and nothing is taken.
#[derive(Default)]
struct Net {
    raised: bool,
    answers: VecDeque<Answer<ModelRoom, 1, MSDU>>,
}

impl Receives<ModelLent, 1> for Net {
    fn round_begins(&mut self) {}
    type Cell<'n>
        = TakesNone
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<1>) -> Room {
        Room::NoneYet
    }
    fn give(&mut self, _: Peer<1>, _: First, _: NonZeroU16) -> Gives<TakesNone, TakesNone> {
        Gives::NoneYet
    }
    fn places(&mut self, _: Peer<1>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl Sends<ModelRoom, 1, MSDU> for Net {
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, _: Peer<1>, _: Eui48, _: Duration) {}
    fn left(&mut self, _: Peer<1>) {}
    fn raised(&mut self) -> QueueSet<1> {
        let mut raised = QueueSet::EMPTY;
        if core::mem::take(&mut self.raised) {
            raised.insert(QueueId::of_tid(WmmUserPriority::UP0));
        }
        raised
    }
    type Way<'n>
        = &'n mut Self
    where
        Self: 'n;

    fn way(&mut self, _: Peer<1>) -> GrantWay<Self::Way<'_>> {
        GrantWay::Free(self)
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, 1, MSDU>> {
        self.answers.pop_front()
    }
}

impl TakesGrant<ModelRoom, 1, MSDU> for &mut Net {
    fn grant(self, mut grant: Grant<ModelRoom, 1, MSDU>) {
        grant.frame()[..ETHERNET].copy_from_slice(&[2, 0, 0, 0, 0, 9, 2, 0, 0, 0, 0, 1, 8, 0]);
        let answer = grant.written(Length::constant::<40>(), More::of(1));
        self.answers.push_back(answer);
    }
}

struct NoDraw;

impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

struct NoEvents;

impl EventSink<DataEvent> for NoEvents {
    fn event(&mut self, _: DataEvent) {}
}

type Desk = UnitDesk<(), 1>;

struct Controller(Desk);

impl<'id, L: AsRef<[u8]>, M: RxMetadata, const PEERS: usize> Told<'id, L, M, PEERS> for Controller {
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

/// Everybody about the port, and the time.
struct World<'r, 'id> {
    engine: Occupied<'r, Engine<'r, 'id>>,
    port: Port<'id>,
    net: Net,
    told: Controller,
    micros: u64,
}

macro_rules! turn {
    ($world:expr) => {
        &mut Turn::<'_, Port<'_>, (Net, NoEvents, Controller, NoDraw)> {
            port: &mut $world.port,
            network: &mut $world.net,
            events: &mut NoEvents,
            told: &mut $world.told,
            draws: &mut NoDraw,
            now: Instant::from_micros($world.micros),
        }
    };
}

impl World<'_, '_> {
    /// `chains` chains end by `air`, one a millisecond, and the next goes behind each. The rate of
    /// the last.
    fn ends(&mut self, air: Air, chains: usize) -> DataRate {
        for _ in 0..chains {
            self.micros += 1_000;
            self.net.raised = true;
            self.port.set_air(BEST_EFFORT, air);
            let _ = self.engine.transmitted(turn!(self));
            self.port.set_air(BEST_EFFORT, Air::Hold);
            let _ = self.engine.offered(turn!(self));
        }
        self.went_at()
    }

    /// The fastest rate of the last chains: behind a loss a frame goes slower than the rate that
    /// the controller holds.
    fn went_at(&self) -> DataRate {
        let last = self.port.published().iter().rev().take(16);
        last.map(|went| went.rate.data_rate()).max().unwrap()
    }
}

/// An HT peer of 20 MHz with the short guard interval, and all legacy rates.
fn peer() -> RatePeer {
    let mut element = [0_u8; 28];
    element[..6].copy_from_slice(&[45, 26, 0x20, 0, 0x17, 0xff]);
    RatePeer {
        format: PeerFormat::Ht {
            width: Width::Mhz20,
            ht: ht_peer_capabilities(&element).unwrap(),
        },
        legacy_rates: NegotiatedLegacyRates::from_rate_elements(
            &[2, 4, 11, 22, 12, 18, 24, 36],
            &[48, 72, 96, 108],
        )
        .unwrap(),
    }
}

fn channel(number: u8) -> SupportedChannel<ModelCaps> {
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel))
        .unwrap();
    SupportedChannel::new(permitted).unwrap()
}

/// Run `body` over an engine whose station is linked to [`peer`], without an agreement: each frame
/// goes alone.
fn linked(body: impl for<'r, 'id> FnOnce(World<'r, 'id>)) {
    let future = pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, channel(1));
            port.set_air(BEST_EFFORT, Air::Hold);
            let policy = ReceivePolicy {
                late: Duration::from_millis(10),
                first: Duration::from_millis(60),
                gap: NonZeroDuration::constant::<100_000>(),
                reassembly: Duration::from_millis(500),
            };
            let interface = InterfacePolicy {
                bss: BssData::unknown(),
                rts: RtsThreshold::Off,
                agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                rates: (),
            };
            let mut room = MaybeUninit::<RoomOf<Engine<'_, '_>>>::uninit();
            let mut fragments = [const { FragmentContext::new() }; 3];
            let engine = Engine::place(
                &mut room,
                (
                    oer_protocols_ieee80211_core_datapath::engine::OneShare,
                    oer_protocols_ieee80211_core_datapath::engine::Lending {
                        section: 8,
                        left_free: 4,
                    },
                ),
                policy,
                (address(OWN), interface),
                install.data,
                install.gate,
                &mut fragments,
            );
            let mut cx = Context::from_waker(Waker::noop());
            let starting = port.start(install.stopped, channel(6), Instant::EPOCH);
            let Ok(StartPoll::Running(running)) =
                port.poll_start(starting, &mut cx, Instant::EPOCH)
            else {
                panic!("the model starts at once");
            };
            let mut world = World {
                engine,
                port,
                net: Net::default(),
                told: Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())),
                micros: 1,
            };
            if let EngineData::Rested(data) = world.engine.data() {
                let _ = data.flows(&running);
            }
            let mut data = world.engine.interface::<StationPart<'_, '_>>().unwrap();
            let ((), _) = data.gate(turn!(world), |gate, port| {
                if let GateNow::Shut(shut) = gate {
                    let _open = shut.open(port, &running);
                }
            });
            let ReceiveRule::Off(off) = data.rule() else {
                panic!("no rule is set at a run's beginning");
            };
            off.set(
                &StationReceive::OtherBssManagement,
                InterfaceProtection::Open,
                &mut world.port,
            );
            let link = StationLink {
                rates: LinkRates {
                    peer: peer(),
                    metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
                },
                bss: BssData::unknown(),
                link: NewLink {
                    data: PeerLink {
                        ends: DataLinkEnds::to_access_point(
                            OwnAddress::new(address(OWN)),
                            Bssid::new(address(PEER)).unwrap(),
                            PeerQos::Qos,
                        ),
                        retry: None,
                        ht: None,
                        windows: [None; 8],
                        management: FrameProtection::Unprotected,
                        sleeps: Duration::ZERO,
                    },
                    first: SequenceNumber::ZERO,
                },
            };
            let PeerPlace::Free(free) = data.access_point() else {
                panic!("no link is there");
            };
            let _ = free.link(link, Carrying::Carrying, turn!(world));
            world.net.raised = true;
            let _ = world.engine.offered(turn!(world));
            body(world);
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(()) = core::future::Future::poll(future, &mut cx) else {
        panic!("the test waits for nothing");
    };
}

/// The peer goes silent, and the rate of the frames that go alone falls to the lowest that the
/// controller has for it, where it stays; it answers again, and the rate rises to where it began.
#[test]
fn losses_of_frames_alone_lower_the_rate_and_answers_raise_it() {
    linked(|mut world| {
        let best = world.ends(Air::Ack, 32);
        assert_eq!(
            best,
            DataRate::from_kbps(72_200),
            "MCS 7 with the short guard interval"
        );
        let lowest = world.ends(Air::NoAck, 4_000);
        assert_eq!(
            lowest,
            DataRate::from_kbps(1_000),
            "the slowest that both sides have"
        );
        assert_eq!(world.ends(Air::NoAck, 4_000), lowest, "it falls no more");
        assert_eq!(world.ends(Air::Ack, 40_000), best, "it rose");
    });
}
