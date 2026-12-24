//! The pump over the data engine and the model port: a pass calls the sections that have work
//! and no other, it wakes at what stands and not at what the last section said, and the
//! installation machine stops the engine's data and lays its places to rest through `drive`.

use core::cell::Cell;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::pin::pin;
use core::task::{Context, Waker};
use std::collections::VecDeque;

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::ethernet::HEADER_LEN as ETHERNET;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow, KeyWritten, PhyRate, PortPools,
    PortRate, PortRates, Protection, Received, RegulatedChannel, RetryPlan, RetryStage, RxMeta,
    RxMetadata, Signal, Station, StationReceive, Stopped, SupportedChannel,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, ClientEvent, CopyPermit, DataPlace, EngineOfStation, EthernetSpan, FragmentContext,
    FrameOf, InterfacePolicy, LendPermit, NewLink, Part, Peer, PeerPlace, Rates, ReceivePolicy,
    ReceiveRule, Rest, Room, StationLink, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::{DataEvent, DataLoss};
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, More, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::numbers::TxNumbers;
use oer_protocols_ieee80211_core_datapath::plane::{
    AggregateRates, BssData, PeerLink, PpduPlan, RateLesson,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::{
    End, Ended, Input, Live, Network, Order, Permit, Request, Rest as MachineRest, Tell, Waited,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::installation::{MachineOf, Parties, drive};
use oer_protocols_ieee80211_testing_model::{
    Air, Anomaly, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES,
    ModelCaps, ModelLent, ModelLink, ModelPort, ModelRoom, StationModel,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_contracts_installation::{Mint, branded};

type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, QueueId<1>>;
const WINDOW: usize = MODEL_PLACES - 1;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type StationEngine<'id> = EngineOfStation<
    'id,
    Port<'id>,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    WINDOW,
>;
type StationPart<'id> = Part<'id, Port<'id>, Station, 1, MODEL_GROUPS, MODEL_AGREEMENTS, WINDOW>;

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const LATE: Duration = Duration::from_millis(10);
const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;

fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

/// The network: so many MSDUs wait, and each grant is answered as the test says.
#[derive(Default)]
struct Net {
    waiting: usize,
    raised: bool,
    /// The grants are held until the test lets them be answered.
    holds: bool,
    held: Vec<Grant<ModelRoom, 1, MSDU>>,
    answers: VecDeque<Answer<ModelRoom, 1, MSDU>>,
    copy_room: u8,
    room_again: Cell<bool>,
    received: usize,
    /// How often the engine's intake asked what was raised.
    asked: u32,
}

impl Net {
    fn offer(&mut self) {
        self.waiting += 1;
        self.raised = true;
    }

    fn answer_held(&mut self) {
        self.holds = false;
        for grant in core::mem::take(&mut self.held) {
            self.grant(grant);
        }
    }

    fn makes_room(&mut self) {
        self.copy_room += 1;
        self.room_again.set(true);
    }
}

impl NetworkWake for Net {
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> NetworkReady {
        let signal = |raised| {
            if raised {
                Signal::Raised
            } else {
                Signal::Quiet
            }
        };
        NetworkReady {
            sends: signal(self.raised || !self.answers.is_empty()),
            receives: signal(self.room_again.get()),
        }
    }
}

impl Receives<ModelLent, 1> for Net {
    fn room(&self, _peer: Peer<1>) -> Room {
        self.room_again.set(false);
        Room::new(0, self.copy_room)
    }
    fn lent(&mut self, _: Peer<1>, _: LendPermit, _unit: ModelLent, _: EthernetSpan) {
        unreachable!("the network takes copies");
    }
    fn copied(&mut self, _: Peer<1>, _: CopyPermit, _frame: &[u8]) {
        self.copy_room -= 1;
        self.received += 1;
    }
}

impl Sends<ModelRoom, 1, MSDU> for Net {
    const GROUP_FRAMES: u8 = 0;

    fn linked(&mut self, _peer: Peer<1>, _station: Eui48) {}
    fn left(&mut self, _peer: Peer<1>) {}
    fn raised(&mut self) -> QueueSet<1> {
        self.asked += 1;
        let mut raised = QueueSet::EMPTY;
        if core::mem::take(&mut self.raised) {
            raised.insert(QueueId::of_tid(WmmUserPriority::UP0));
        }
        raised
    }
    fn grant(&mut self, mut grant: Grant<ModelRoom, 1, MSDU>) {
        if self.holds {
            self.held.push(grant);
            return;
        }
        let answer = if self.waiting == 0 {
            grant.unused()
        } else {
            self.waiting -= 1;
            grant.frame()[..ETHERNET].copy_from_slice(&[2, 0, 0, 0, 0, 9, 2, 0, 0, 0, 0, 1, 8, 0]);
            let more = if self.waiting == 0 {
                More::No
            } else {
                More::Yes
            };
            grant.written(Length::constant::<40>(), more)
        };
        self.answers.push_back(answer);
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, 1, MSDU>> {
        self.answers.pop_front()
    }
}

/// One rate for every single; nothing aggregates.
struct OneRate<'id>(PortRate<'id, ModelCaps>);

impl<'id> Rates<'id, ModelCaps> for OneRate<'id> {
    fn single<const PEERS: usize>(
        &mut self,
        _plan: PpduPlan<PEERS>,
    ) -> RetryPlan<PortRate<'id, ModelCaps>> {
        RetryPlan::new(RetryStage {
            rate: self.0,
            transmissions: NonZeroU8::MIN,
            protection: Protection::None,
        })
    }
    fn aggregate<const PEERS: usize>(
        &mut self,
        _plan: PpduPlan<PEERS>,
    ) -> Option<AggregateRates<'id, ModelCaps>> {
        None
    }
    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        _peer: Peer<PEERS>,
        _lesson: RateLesson<A, B, D>,
        _now: Instant,
    ) {
    }
}

struct NoDraw;

impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// The engine tells a controller that wants nothing.
struct Deaf;

impl<'id> Told<'id> for Deaf {
    fn gate_closed(&mut self) {}
    fn key_ended<const PEERS: usize>(&mut self, _peer: Peer<PEERS>, _end: KeyWritten) {}
    fn reply_owed<const PEERS: usize>(&mut self, _peer: Peer<PEERS>) {}
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        _of: FrameOf<PEERS>,
        _frame: &Received<'_, M>,
    ) {
    }
    fn client<const PEERS: usize>(&mut self, _event: ClientEvent<PEERS>) {}
    fn tid_named<const PEERS: usize>(
        &mut self,
        _peer: Peer<PEERS>,
        _tid: WmmUserPriority,
        _number: SequenceNumber,
    ) {
    }
}

#[derive(Default)]
struct Events(Vec<DataEvent>);

impl EventSink<DataEvent> for Events {
    fn event(&mut self, event: DataEvent) {
        self.0.push(event);
    }
}

/// What the installation machine told, by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    Flows,
    Started,
    Halted,
    Interrupted,
    Held(Waited),
    Released,
}

/// Everybody beside the port: the engine with its ends, and the controller.
struct Radio<'e, 'id> {
    engine: &'e mut StationEngine<'id>,
    net: Net,
    rates: OneRate<'id>,
    events: Events,
    now: Instant,
    order: Option<Order<'id>>,
    permit: Option<Permit<'id>>,
    heard: Vec<Heard>,
}

/// A section's turn of `$radio` over `$port`.
macro_rules! lent {
    ($radio:expr, $port:expr) => {
        &mut Turn {
            port: $port,
            network: &mut $radio.net,
            rates: &mut $radio.rates,
            events: &mut $radio.events,
            told: &mut Deaf,
            draws: &mut NoDraw,
            now: $radio.now,
        }
    };
}

/// The engine's data at `$place`, or the test ends.
macro_rules! data {
    ($radio:expr, $place:ident) => {
        match $radio.engine.data::<StationPart<'_>>() {
            DataPlace::$place(data) => data,
            _ => panic!("the data is not {}", stringify!($place)),
        }
    };
}

impl<'id> Parties<'id, Port<'id>> for Radio<'_, 'id> {
    fn stop_data(&mut self, port: &mut Port<'id>) -> Rest {
        data!(self, Flowing).stop(lent!(self, port))
    }
    fn rest(&mut self, stopped: &Stopped<'id>, port: &mut Port<'id>) {
        data!(self, Stopped).rest(stopped, port, &mut self.events);
    }
    fn tell(&mut self, tell: Tell<'id>) {
        match tell {
            Tell::EndTokens(order) => self.order = Some(order),
            Tell::DataFlows => {
                let _ = data!(self, Rested).flows();
                self.heard.push(Heard::Flows);
            }
            Tell::EndBinding | Tell::StopNetwork => {}
        }
    }
    fn ended(&mut self, ended: Ended<'id>) {
        match ended {
            Ended::Request(end, permit) => {
                self.permit = Some(permit);
                self.heard.push(match end {
                    Ok(End::Started) => Heard::Started,
                    Ok(End::Halted) => Heard::Halted,
                    Err(unreached) => panic!("the request ends as asked: {unreached:?}"),
                });
            }
            Ended::Released => self.heard.push(Heard::Released),
        }
    }
    fn interrupted(&mut self) {
        self.heard.push(Heard::Interrupted);
    }
    fn held(&mut self, waiting: Waited) {
        self.heard.push(Heard::Held(waiting));
    }
}

fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

/// Carry `input` out, and every round the machine asks for: the data's rests together.
fn step<'id>(
    machine: &mut MachineOf<'id, Port<'id>>,
    input: Input<'id, SupportedChannel<ModelCaps>>,
    port: &mut Port<'id>,
    radio: &mut Radio<'_, 'id>,
) -> Rest {
    let now = radio.now;
    let mut carried = drive(machine, input, port, radio, &mut cx(), now);
    let mut data = carried.data;
    while carried.machine == MachineRest::Round {
        carried = drive(machine, Input::Turn, port, radio, &mut cx(), now);
        data = data.and(carried.data);
    }
    data
}

impl<'id> Radio<'_, 'id> {
    /// The radio runs: its gate opens, its rule is set and its link made, open and without QoS.
    fn runs(&mut self, port: &mut Port<'id>) {
        let Some(Permit::Live(Live::Running(live))) = self.permit.take() else {
            panic!("the start gave the controller its half of the run");
        };
        let ((), _) = data!(self, Flowing).gate(lent!(self, port), |gate, port| {
            let GateNow::Shut(shut) = gate else {
                panic!("the gate is shut");
            };
            let _open = shut.open(port, &live);
        });
        self.permit = Some(Permit::Live(Live::Running(live)));
        let mut data = data!(self, Flowing);
        let ReceiveRule::Off(off) = data.rule() else {
            panic!("no rule is set at a run's beginning");
        };
        off.set(&StationReceive::OtherBssManagement, port);
        assert_eq!(
            port.interface_state::<Station>().receive,
            Some(address(OWN))
        );
        let link = StationLink {
            bss: BssData::unknown(),
            link: NewLink {
                data: PeerLink {
                    header: DataHeaderTemplate::to_access_point(
                        OwnAddress::new(address(OWN)),
                        Bssid::new(address(PEER)).unwrap(),
                        PeerQos::NonQos,
                        LinkProtection::Open,
                    ),
                    retry: None,
                    ht: None,
                    windows: [None; 8],
                    management: FrameProtection::Unprotected,
                },
                port: ModelLink { key: None },
                numbers: TxNumbers::new(SequenceCounter::new(SequenceNumber::ZERO), None),
            },
        };
        let mut data = data!(self, Flowing);
        let PeerPlace::Free(free) = data.access_point() else {
            panic!("no link is there");
        };
        let _ = free.link(link, Carrying::Carrying, lent!(self, port));
        self.net.asked = 0;
    }

    /// One pass over what came: what it leaves to do.
    fn pass(&mut self, port: &mut Port<'id>, owed: Rest) -> Rest {
        let came = Came::poll(port, &mut self.net, &mut cx());
        data::turn(self.engine, owed, came, lent!(self, port))
    }
}

/// A Data frame of the access point's.
fn frame(sequence: u16) -> Vec<u8> {
    let mut frame = vec![0x08, 0x02, 0, 0];
    frame.extend(OWN);
    frame.extend(PEER);
    frame.extend(PEER);
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x00]);
    frame.extend([7; 20]);
    frame
}

fn channel() -> Channel {
    Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap()
}

/// Run `body` over an installation of the model and the engine, the radio running.
fn running(
    body: impl for<'id> FnOnce(&mut MachineOf<'id, Port<'id>>, &mut Port<'id>, &mut Radio<'_, 'id>),
) {
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel()))
        .unwrap();
    let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
    let future = pin!(branded(
        async |mint: Mint<'_, PortPools<StationModel>>, _grant| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, on);
            for category in WmmAccessCategory::ALL {
                port.set_air(category, Air::Hold);
            }
            let rate = port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
            let policy = ReceivePolicy {
                late: LATE,
                gap: Duration::from_millis(100),
                reassembly: Duration::from_millis(500),
            };
            let interface = InterfacePolicy {
                bss: BssData::unknown(),
                agreements: BankShare::new(MODEL_AGREEMENTS as u8),
            };
            let mut slot = MaybeUninit::uninit();
            let engine = StationEngine::place(
                &mut slot,
                8,
                policy,
                (address(OWN), interface),
                install.data,
                install.gate,
                &mut [] as &mut [FragmentContext; 0],
            );
            let mut place = MaybeUninit::uninit();
            let (machine, live) =
                MachineOf::<Port<'_>>::place(&mut place, install.stopped, install.right);
            let mut radio = Radio {
                engine,
                net: Net {
                    copy_room: 8,
                    ..Net::default()
                },
                rates: OneRate(rate),
                events: Events::default(),
                now: Instant::from_micros(1),
                order: None,
                permit: None,
                heard: Vec::new(),
            };
            let run = Request::run(live, on, None);
            let _ = step(machine, Input::Request(run), &mut port, &mut radio);
            assert_eq!(radio.heard, [Heard::Flows, Heard::Started]);
            radio.runs(&mut port);
            body(machine, &mut port, &mut radio);
        }
    ));
    assert!(core::future::Future::poll(future, &mut cx()).is_ready());
}

/// The one thing that came.
#[derive(Clone, Copy, Debug)]
enum One {
    Nothing,
    AChainEnded,
    AUnitLanded,
    TheNetworkHasRoom,
    TheNetworkSends,
    ARoundIsOwed,
    TheDeadline,
}

/// With one source ready a pass calls that section and no other: a wake that ran every section
/// cost the radio half of its rate once.
#[test]
fn one_source_ready_calls_one_section() {
    for (one, rounds, intakes, settled) in [
        (One::Nothing, 0, false, 0),
        (One::AChainEnded, 0, true, 1),
        (One::AUnitLanded, 1, false, 0),
        (One::TheNetworkHasRoom, 1, false, 0),
        (One::TheNetworkSends, 0, true, 0),
        (One::ARoundIsOwed, 0, true, 0),
        (One::TheDeadline, 1, false, 0),
    ] {
        running(|_, port, radio| {
            let mut owed = Rest::Event;
            match one {
                One::Nothing => {}
                One::AChainEnded => {
                    radio.net.offer();
                    let _ = radio.pass(port, owed);
                    assert_eq!(port.chains_on(BEST_EFFORT), 1);
                    port.set_air(BEST_EFFORT, Air::Ack);
                }
                One::AUnitLanded => port.land(&frame(1), RxMeta::unavailable(channel())),
                One::TheNetworkHasRoom => radio.net.makes_room(),
                One::TheNetworkSends => radio.net.offer(),
                One::ARoundIsOwed => owed = Rest::Round,
                One::TheDeadline => {
                    radio.net.copy_room = 0;
                    port.land(&frame(1), RxMeta::unavailable(channel()));
                    let _ = radio.pass(port, owed);
                    radio.now = radio.engine.deadline().expect("the unit waits");
                }
            }
            let (before, chains) = (port.counts().rounds, port.chains_on(BEST_EFFORT));
            radio.net.asked = 0;
            radio
                .net
                .room_again
                .set(matches!(one, One::TheNetworkHasRoom));
            assert_eq!(radio.pass(port, owed), Rest::Event, "{one:?}");
            assert_eq!(port.counts().rounds - before, rounds, "{one:?}");
            assert_eq!(radio.net.asked > 0, intakes, "{one:?}");
            if settled > 0 {
                assert_eq!((chains, port.chains_on(BEST_EFFORT)), (1, 0), "{one:?}");
            }
        });
    }
}

/// A unit waits for the network, then the network sends: the section that ran last says nothing
/// of the unit, and the pump wakes at its time for all that.
#[test]
fn a_wake_that_stands_is_not_lost_by_a_later_section() {
    running(|_, port, radio| {
        let clock = VirtualClock::<4>::starting_at(radio.now);
        radio.net.copy_room = 0;
        port.land(&frame(1), RxMeta::unavailable(channel()));
        let owed = radio.pass(port, Rest::Event);
        radio.net.offer();
        let owed = radio.pass(port, owed);
        assert_eq!(owed, Rest::Event);
        let late = radio.now.checked_add(LATE).unwrap();
        {
            let mut wait = pin!(data::wait(radio.engine, port, &mut radio.net, owed, &clock));
            assert!(wait.as_mut().poll(&mut cx()).is_pending());
            assert_eq!(clock.next_deadline(), Some(late));
            clock.advance_to(late);
            assert!(wait.as_mut().poll(&mut cx()).is_ready());
        }
        radio.now = clock.now();
        let _ = radio.pass(port, owed);
        assert_eq!(radio.engine.deadline(), None, "it is refused late");
        assert_eq!((radio.net.received, port.places_held()), (0, 0));
    });
}

/// Whether a wait, begun and let go, ends at once.
fn ready<'id>(
    radio: &mut Radio<'_, 'id>,
    port: &mut Port<'id>,
    owed: Rest,
    clock: &VirtualClock<4>,
) -> bool {
    let wait = pin!(data::wait(radio.engine, port, &mut radio.net, owed, clock));
    wait.poll(&mut cx()).is_ready()
}

/// A wait ends for each source, and for a round that is owed; let go, it took nothing.
#[test]
fn a_wait_ends_for_what_comes_and_takes_nothing() {
    running(|_, port, radio| {
        let clock = VirtualClock::<4>::starting_at(radio.now);
        assert!(!ready(radio, port, Rest::Event, &clock));
        assert!(ready(radio, port, Rest::Round, &clock));
        port.land(&frame(1), RxMeta::unavailable(channel()));
        for _ in 0..2 {
            assert!(
                ready(radio, port, Rest::Event, &clock),
                "the unit is there yet"
            );
        }
        let _ = radio.pass(port, Rest::Event);
        assert_eq!(radio.net.received, 1);
        radio.net.offer();
        for _ in 0..2 {
            assert!(ready(radio, port, Rest::Event, &clock), "so is the offer");
        }
        let _ = radio.pass(port, Rest::Event);
        assert!(!ready(radio, port, Rest::Event, &clock));
        port.raise(Anomaly::MacFatal);
        assert!(ready(radio, port, Rest::Event, &clock));
    });
}

/// The port needs a stop while a frame is on the air: the machine stops the engine's data and
/// the radio, the frame ends with its fate unknown, and every place rests. A second run is as
/// the first.
#[test]
fn the_machine_stops_the_engines_data_and_lays_it_to_rest() {
    running(|machine, port, radio| {
        for run in 0..2 {
            radio.net.offer();
            let _ = radio.pass(port, Rest::Event);
            assert_eq!(port.chains_on(BEST_EFFORT), 1);
            port.raise(Anomaly::MacFatal);
            let came = Came::poll(port, &mut radio.net, &mut cx());
            assert!(came.port.needs_stop.is_raised());
            radio.heard.clear();
            radio.events.0.clear();
            let _ = step(machine, Input::NeedsStop, port, radio);
            assert_eq!(radio.heard, [Heard::Interrupted], "run {run}");
            assert_eq!(
                radio.events.0,
                [DataEvent::DataLost(DataLoss::Indeterminate)]
            );
            assert!(matches!(
                radio.engine.data::<StationPart<'_>>(),
                DataPlace::Rested(_)
            ));
            // The controller's half of the run ended with it.
            let Some(Permit::Live(live)) = radio.permit.take() else {
                panic!("the controller has its permit");
            };
            radio.heard.clear();
            let _ = step(
                machine,
                Input::Request(Request::halt(live, None)),
                port,
                radio,
            );
            assert_eq!(radio.heard, [Heard::Halted]);
            let Some(Permit::Live(Live::Stopped(stopped))) = radio.permit.take() else {
                panic!("the radio is stopped");
            };
            let on = SupportedChannel::new(
                oer_protocols_radio_regulatory::TEST_DOMAIN
                    .permit(RegulatedChannel::from(channel()))
                    .unwrap(),
            )
            .unwrap();
            let _ = step(
                machine,
                Input::Request(Request::run(stopped, on, None)),
                port,
                radio,
            );
            port.set_air(BEST_EFFORT, Air::Hold);
            radio.runs(port);
        }
    });
}

/// A release waits for a buffer that the network holds: the pump's pass takes it back though
/// the data rests, and then the installation is released.
#[test]
fn a_buffer_comes_home_through_the_pump_after_the_data_stopped() {
    running(|machine, port, radio| {
        radio.net.holds = true;
        radio.net.offer();
        let _ = radio.pass(port, Rest::Event);
        assert_eq!(radio.net.held.len(), 1);
        let permit = radio.permit.take().unwrap();
        radio.heard.clear();
        let release = Request::release(permit, Network::Stays, None);
        let _ = step(machine, Input::Request(release), port, radio);
        let order = radio.order.take().expect("the release ended the tokens");
        let _ = step(machine, Input::TokensEnded(order.ended()), port, radio);
        assert_eq!(radio.heard.last(), Some(&Heard::Held(Waited::Memory)));
        radio.net.answer_held();
        let _ = radio.pass(port, Rest::Event);
        let _ = step(machine, Input::Turn, port, radio);
        assert_eq!(radio.heard.last(), Some(&Heard::Released));
    });
}
