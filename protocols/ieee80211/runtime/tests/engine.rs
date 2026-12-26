//! The pump over the data engine and the model port: a pass calls the sections that have work
//! and no other, it wakes at what stands and not at what the last section said, and the
//! installation machine stops the engine's data and lays its places to rest through `drive`.

use core::cell::Cell;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::collections::VecDeque;

use oer_portable_memory_hand_over::{Circulating, Circulation, Ends, generation};
use oer_portable_memory_placement::{Ground, Occupied};
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::ethernet::HEADER_LEN as ETHERNET;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::Released;
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow, InterfaceProtection, PhyRate,
    PortPools, PortRate, PortRates, Protection, RegulatedChannel, Retired, RetryPlan, RetryStage,
    RetuneCause, RoomsHome, Running, RxMeta, RxMetadata, Signal, Station, StationReceive, Stopped,
    SupportedChannel,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, CopyPermit, EngineData, EngineGate, EngineOfStation, FragmentContext,
    InterfacePolicy, LendPermit, NewLink, Part, Peer, PeerPlace, Rates, ReceivePolicy, ReceiveRule,
    Rest, Room, RoomOf, StationLink, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::{DataEvent, DataLoss};
use oer_protocols_ieee80211_core_datapath::heard::{
    Heard as HeardUnit, Shares, UnitDesk, UnitTicket,
};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, More, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::plane::{
    AggregateRates, BssData, PeerLink, PpduPlan, RateLesson,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::keeper::{
    Keeper, NotMoved, RADIO_TICKETS, RadioAnswer, RadioCommand, RadioEndWord, RadioEnded,
    RadioTickets, RadioWord,
};
use oer_protocols_ieee80211_core_installation::mover::{
    self, Move, MoveEnd, Mover, Rests, Stands, Window,
};
use oer_protocols_ieee80211_core_installation::{
    End, Ended, Input, Live, Network, Order, Permit, Request, Tell, Unreached, Waited,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::installation::{MachineOf, Parties, drive};
use oer_protocols_ieee80211_runtime::mover::walk;
use oer_protocols_ieee80211_runtime::radio::{
    self, Beside, ControllerEnd, Level, Others, RadioEnd, RadioTicket,
};
use oer_protocols_ieee80211_testing_model::{
    Air, Anomaly, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES,
    ModelCaps, ModelLent, ModelPort, ModelRoom, Programmed, StationModel,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, MsduParts, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_contracts_installation::Mint;

type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
const WINDOW: usize = MODEL_PLACES - 1;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type StationEngine<'r, 'id> = EngineOfStation<
    'r,
    'id,
    Port<'id>,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
>;
type StationPart<'r, 'id> =
    Part<'r, 'id, Port<'id>, Station, 1, MODEL_GROUPS, MODEL_AGREEMENTS, MODEL_PLACES, WINDOW>;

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
    /// It was asked for its room and given nothing since.
    asked_in_vain: Cell<bool>,
    room_again: bool,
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
        self.room_again |= self.asked_in_vain.replace(false);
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
            receives: signal(self.room_again),
        }
    }
}

impl Receives<ModelLent, 1> for Net {
    fn round_begins(&mut self) {
        self.room_again = false;
    }
    fn room(&self, _peer: Peer<1>) -> Room {
        // Before the room is read, so that what is made beside the reading raises.
        self.asked_in_vain.set(true);
        Room::new(0, self.copy_room)
    }
    fn lent(&mut self, _: LendPermit, _unit: LentData<ModelLent, 1>) {
        unreachable!("the network takes copies");
    }
    fn copied(&mut self, _: Peer<1>, _: CopyPermit, _frame: MsduParts<'_>) {
        self.asked_in_vain.set(false);
        self.copy_room -= 1;
        self.received += 1;
    }
}

impl Sends<ModelRoom, 1, MSDU> for Net {
    /// Its queue grows.
    const BUFFERS: usize = usize::MAX;

    fn linked(&mut self, _peer: Peer<1>, _station: Eui48, _sleeps: Duration) {}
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

/// The engine tells a controller that hears the gate alone.
/// One ticket is enough for who reads a unit as it comes.
type Desk = UnitDesk<(), 1>;

fn desk() -> Desk {
    UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())
}

struct Controller {
    desk: Desk,
}

impl Default for Controller {
    fn default() -> Self {
        Self { desk: desk() }
    }
}

impl<'id, L: AsRef<[u8]>, M: RxMetadata, const PEERS: usize> Told<'id, L, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.desk
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }
    fn heard(&mut self, unit: HeardUnit<L, M, UnitTicket<(), 1>, PEERS>) {
        self.desk.back(unit.read());
    }
    fn stranger(&mut self, _: IndividualAddress) {}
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
    Started,
    Halted,
    Failed,
    Interrupted,
    Held(Waited),
    Released,
}

/// Everybody beside the port: the engine with its ends, and the controller.
struct Radio<'e, 'id> {
    engine: Occupied<'e, StationEngine<'e, 'id>>,
    net: Net,
    rates: OneRate<'id>,
    events: Events,
    told: Controller,
    now: Instant,
    order: Option<Order<'id>>,
    permit: Option<Permit<'id>>,
    heard: Vec<Heard>,
    /// The next request ends without what it asked.
    fails: bool,
}

/// What a section is lent here.
type Section<'t, 'id> = Turn<'t, Port<'id>, (Net, OneRate<'id>, Events, Controller, NoDraw)>;

/// A section's turn of `$radio` over `$port`.
macro_rules! lent {
    ($radio:expr, $port:expr) => {
        &mut Section {
            port: $port,
            network: &mut $radio.net,
            rates: &mut $radio.rates,
            events: &mut $radio.events,
            told: &mut $radio.told,
            draws: &mut NoDraw,
            now: $radio.now,
        }
    };
}

/// The engine's data at `$place`, or the test ends.
macro_rules! data {
    ($radio:expr, $place:ident) => {
        match $radio.engine.data() {
            EngineData::$place(data) => data,
            _ => panic!("the data is not {}", stringify!($place)),
        }
    };
}

/// The station's data, which flows, or the test ends.
macro_rules! flowing {
    ($radio:expr) => {
        $radio
            .engine
            .interface::<StationPart<'_, '_>>()
            .expect("the data flows")
    };
}

impl<'id> Parties<'id, Port<'id>> for Radio<'_, 'id> {
    fn stop_data(&mut self, port: &mut Port<'id>) -> Rest {
        data!(self, Flowing).stop(lent!(self, port))
    }
    fn rest(&mut self, stopped: &Stopped<'id>, port: &mut Port<'id>) {
        data!(self, Stopped).rest(stopped, port, &mut self.events);
    }
    fn rooms_home(&mut self, retired: Retired<'id>) -> RoomsHome<'id> {
        self.engine.ends(retired, |_| {}, |_| {})
    }
    fn tell(&mut self, tell: Tell<'id>) {
        match tell {
            Tell::EndTokens(order) => self.order = Some(order),
            Tell::EndBinding | Tell::StopNetwork => {}
        }
    }
    fn ended(&mut self, ended: Ended<'id>, running: Option<&Running<'id>>, port: &mut Port<'id>) {
        match ended {
            Ended::Request(end, permit) => {
                // A start's end, not a move's: by the proof that comes with it the data flows and the
                // gate opens, in this very step.
                if let Some(running) = running
                    && let EngineData::Rested(data) = self.engine.data()
                {
                    let _ = data.flows(running);
                    let ((), _) = flowing!(self).gate(lent!(self, port), |gate, port| {
                        let GateNow::Shut(shut) = gate else {
                            panic!("the gate is shut");
                        };
                        let _open = shut.open(port, running);
                    });
                }
                self.permit = Some(permit);
                self.heard.push(match end {
                    Ok(End::Started) => Heard::Started,
                    Ok(End::Halted) => Heard::Halted,
                    Err(_) if self.fails => Heard::Failed,
                    Err(unreached) => panic!("the request ends as asked: {unreached:?}"),
                });
            }
            Ended::Released(_) => self.heard.push(Heard::Released),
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

/// Carry `input` out: what the data's stop leaves to do.
fn step<'id>(
    machine: &mut MachineOf<'id, Port<'id>>,
    input: Input<'id, SupportedChannel<ModelCaps>>,
    port: &mut Port<'id>,
    radio: &mut Radio<'_, 'id>,
) -> Rest {
    let now = radio.now;
    drive(machine, input, port, radio, &mut cx(), now).data
}

impl<'id> Radio<'_, 'id> {
    /// The radio runs, its gate open: its rule is set and its link made, open and without QoS.
    fn runs(&mut self, machine: &MachineOf<'id, Port<'id>>, port: &mut Port<'id>) {
        let Some(Permit::Live(Live::Running(permit))) = &self.permit else {
            panic!("the start gave the controller its permit");
        };
        assert!(machine.live(permit).is_some(), "the radio runs");
        assert!(matches!(self.engine.gate_now(), EngineGate::Open(_)));
        let mut data = flowing!(self);
        let ReceiveRule::Off(off) = data.rule() else {
            panic!("no rule is set at a run's beginning");
        };
        off.set(
            &StationReceive::OtherBssManagement,
            InterfaceProtection::Open,
            port,
        );
        assert_eq!(
            port.interface_state::<Station>()
                .receive
                .map(|rule| rule.address),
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
                    sleeps: Duration::ZERO,
                },
                first: SequenceNumber::ZERO,
            },
        };
        let mut data = flowing!(self);
        let PeerPlace::Free(free) = data.access_point() else {
            panic!("no link is there");
        };
        let _ = free.link(link, Carrying::Carrying, lent!(self, port));
        self.net.asked = 0;
    }

    /// One pass over what came: what it leaves to do.
    fn pass(&mut self, port: &mut Port<'id>, owed: Rest) -> Rest {
        let came = Came::poll(port, &mut self.net, &mut cx(), self.now);
        data::turn(&mut self.engine, owed, came, lent!(self, port))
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

/// A QoS Data frame of the access point's with two MSDUs in it.
fn amsdu_of_two(sequence: u16) -> Vec<u8> {
    let mut frame = vec![0x88, 0x02, 0, 0];
    frame.extend(OWN);
    frame.extend(PEER);
    frame.extend(PEER);
    frame.extend((sequence << 4).to_le_bytes());
    // QoS Control: TID 0, an A-MSDU is present.
    frame.extend([0x80, 0]);
    for _ in 0..2 {
        frame.extend(OWN);
        frame.extend(PEER);
        // LLC/SNAP and 20 octets: 28, so the next begins on four octets with two of padding.
        frame.extend(28_u16.to_be_bytes());
        frame.extend([0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x00]);
        frame.extend([7; 20]);
        frame.extend([0; 2]);
    }
    frame.truncate(frame.len() - 2);
    frame
}

fn channel() -> Channel {
    Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap()
}

/// The port's channel of 2.4 GHz with this number.
fn permitted(number: u8) -> SupportedChannel<ModelCaps> {
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel))
        .unwrap();
    SupportedChannel::new(permitted).unwrap()
}

/// The octets on which an installation lays its engine: a static's, in an image.
type EngineGround = Ground<{ size_of::<RoomOf<StationEngine<'static, 'static>>>() }>;

/// Run `body` over an installation of the model and the engine, the radio running.
fn running(
    body: impl for<'id> FnOnce(&mut MachineOf<'id, Port<'id>>, &mut Port<'id>, &mut Radio<'_, 'id>),
) {
    let _: usize = running_on(&mut EngineGround::new(), body);
}

/// The same with the engine on `ground`, which is let go behind `body`: how many buffers of
/// received units are out then.
fn running_on(
    ground: &mut EngineGround,
    body: impl for<'id> FnOnce(&mut MachineOf<'id, Port<'id>>, &mut Port<'id>, &mut Radio<'_, 'id>),
) -> usize {
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel()))
        .unwrap();
    let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
    let future = pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, on);
            for category in WmmAccessCategory::ALL {
                port.set_air(category, Air::Hold);
            }
            let rate = port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
            let policy = ReceivePolicy {
                late: LATE,
                first: Duration::from_millis(60),
                gap: Duration::from_millis(100),
                reassembly: Duration::from_millis(500),
            };
            let interface = InterfacePolicy {
                bss: BssData::unknown(),
                agreements: BankShare::new(MODEL_AGREEMENTS as u8),
            };
            let engine = StationEngine::place(
                ground.lay(),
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
                told: Controller::default(),
                now: Instant::from_micros(1),
                order: None,
                permit: None,
                heard: Vec::new(),
                fails: false,
            };
            let run = Request::run(live, on, None);
            let _ = step(machine, Input::Request(run), &mut port, &mut radio);
            assert_eq!(radio.heard, [Heard::Started]);
            radio.runs(machine, &mut port);
            body(machine, &mut port, &mut radio);
            drop(radio);
            port.buffers_out()
        }
    ));
    let Poll::Ready(out) = core::future::Future::poll(future, &mut cx()) else {
        panic!("the test waits for nothing");
    };
    out
}

/// Two installations, each with a brand of its own, lay their engines on one ground. The first is
/// let go in the middle of its run, a unit still waiting for the network: its buffer comes home,
/// and the second begins with nothing of it.
#[test]
fn a_second_installation_lies_on_the_ground_of_the_first() {
    let mut ground = EngineGround::new();
    for _ in 0..2 {
        let out = running_on(&mut ground, |_, port, radio| {
            assert_eq!(radio.engine.deadline(), None, "nothing waits yet");
            radio.net.copy_room = 0;
            port.land(&frame(1), RxMeta::unavailable(channel()));
            let _ = radio.pass(port, Rest::Event);
            assert!(radio.engine.deadline().is_some(), "the unit waits");
            assert_eq!(port.buffers_out(), 1);
        });
        assert_eq!(out, 0, "the engine let it go");
    }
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
/// cost the radio half of its rate once. The section took what the source said: the next wait
/// has nothing, and the level gives the CPU up.
#[test]
fn one_source_ready_calls_one_section() {
    for (one, rounds, intakes, settled) in [
        (One::Nothing, 0, false, 0),
        (One::AChainEnded, 0, true, 1),
        (One::AUnitLanded, 1, false, 0),
        (One::TheNetworkHasRoom, 1, false, 0),
        (One::TheNetworkSends, 0, true, 0),
        (One::ARoundIsOwed, 0, true, 0),
        // It ends the frames whose time is over: an intake too.
        (One::TheDeadline, 1, true, 0),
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
                One::TheNetworkHasRoom => {}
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
            radio.net.room_again = matches!(one, One::TheNetworkHasRoom);
            assert_eq!(radio.pass(port, owed), Rest::Event, "{one:?}");
            assert_eq!(port.counts().rounds - before, rounds, "{one:?}");
            assert_eq!(radio.net.asked > 0, intakes, "{one:?}");
            if settled > 0 {
                assert_eq!((chains, port.chains_on(BEST_EFFORT)), (1, 0), "{one:?}");
            }
            let clock = VirtualClock::<4>::starting_at(radio.now);
            assert!(!ready(radio, port, Rest::Event, &clock), "{one:?} stands");
        });
    }
}

/// A unit waited for the network and was refused late, and then the network has room: nothing
/// waits for it any more, and its signal is taken for all that.
#[test]
fn room_that_nobody_waits_for_wakes_once() {
    running(|_, port, radio| {
        radio.net.copy_room = 0;
        port.land(&frame(1), RxMeta::unavailable(channel()));
        let _ = radio.pass(port, Rest::Event);
        radio.now = radio.engine.deadline().expect("the unit waits");
        let _ = radio.pass(port, Rest::Event);
        assert_eq!(port.places_held(), 0, "it went back late");
        radio.net.makes_room();
        let clock = VirtualClock::<4>::starting_at(radio.now);
        assert!(ready(radio, port, Rest::Event, &clock));
        assert_eq!(radio.pass(port, Rest::Event), Rest::Event);
        assert!(!ready(radio, port, Rest::Event, &clock));
        // One wake an answer: the application reads on, and nobody is woken again.
        radio.net.makes_room();
        assert!(!ready(radio, port, Rest::Event, &clock));
        // It was given a frame behind its last answer: an application that reads it wakes nobody.
        port.land(&frame(2), RxMeta::unavailable(channel()));
        let _ = radio.pass(port, Rest::Event);
        radio.net.makes_room();
        assert!(!ready(radio, port, Rest::Event, &clock));
    });
}

/// Two MSDUs in one frame where there is room for one: the frame waits behind an answer that
/// was not "none", and the room that is made then raises for it.
#[test]
fn room_that_was_too_small_wakes_as_it_grows() {
    running(|_, port, radio| {
        radio.net.copy_room = 1;
        port.land(&amsdu_of_two(1), RxMeta::unavailable(channel()));
        let _ = radio.pass(port, Rest::Event);
        assert_eq!((radio.net.received, port.places_held()), (0, 1), "it waits");
        let clock = VirtualClock::<4>::starting_at(radio.now);
        assert!(!ready(radio, port, Rest::Event, &clock));
        radio.net.makes_room();
        assert!(ready(radio, port, Rest::Event, &clock));
        let _ = radio.pass(port, Rest::Event);
        assert_eq!((radio.net.received, port.places_held()), (2, 0));
        assert!(!ready(radio, port, Rest::Event, &clock));
    });
}

/// A ring that one service does not empty: the port's fact stands for the rest, and the next
/// pass is a receive round and no intake.
#[test]
fn what_a_round_left_in_the_ring_is_a_receive_rounds() {
    running(|_, port, radio| {
        port.set_frontier(1);
        for sequence in 1..3 {
            port.land(&frame(sequence), RxMeta::unavailable(channel()));
        }
        let clock = VirtualClock::<4>::starting_at(radio.now);
        for received in 1..3 {
            assert!(ready(radio, port, Rest::Event, &clock));
            assert_eq!(radio.pass(port, Rest::Event), Rest::Event);
            assert_eq!((radio.net.received, radio.net.asked), (received, 0));
        }
        assert!(!ready(radio, port, Rest::Event, &clock));
    });
}

/// A gate that closes over a quiet air is shut in the call that asks it: no event would come
/// for it.
#[test]
fn a_gate_over_a_quiet_air_is_shut_at_once() {
    running(|_, port, radio| {
        let now = radio.now;
        let ((), rest) = flowing!(radio).gate(lent!(radio, port), |gate, port| {
            let GateNow::Open(open) = gate else {
                panic!("the gate is open");
            };
            let _closing = open.begin_close(port, now);
        });
        assert_eq!(rest, Rest::Event);
        assert!(matches!(radio.engine.gate_now(), EngineGate::Shut(_)));
        let clock = VirtualClock::<4>::starting_at(radio.now);
        assert!(!ready(radio, port, rest, &clock));
    });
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
            let mut wait = pin!(data::wait(
                &radio.engine,
                port,
                &mut radio.net,
                owed,
                &clock
            ));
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

/// The wait sleeps to the sooner of the engine's deadline and the port's, and the port says
/// then what it waited for.
#[test]
fn a_wait_sleeps_to_the_sooner_of_the_two_deadlines() {
    for ports in [LATE.as_micros() - 1, LATE.as_micros() + 1] {
        running(|_, port, radio| {
            radio.net.copy_room = 0;
            port.land(&frame(1), RxMeta::unavailable(channel()));
            let _ = radio.pass(port, Rest::Event);
            let engines = radio.engine.deadline().expect("the unit waits");
            let ports = radio.now.checked_add(Duration::from_micros(ports)).unwrap();
            port.raise_at(ports, Anomaly::MacFatal);
            let clock = VirtualClock::<4>::starting_at(radio.now);
            let sooner = engines.min(ports);
            {
                let mut wait = pin!(data::wait(
                    &radio.engine,
                    port,
                    &mut radio.net,
                    Rest::Event,
                    &clock
                ));
                assert!(wait.as_mut().poll(&mut cx()).is_pending());
                assert_eq!(clock.next_deadline(), Some(sooner));
                clock.advance_to(sooner);
                let Poll::Ready(came) = wait.as_mut().poll(&mut cx()) else {
                    panic!("the sooner deadline ends the wait");
                };
                assert_eq!(came.port.needs_stop.is_raised(), ports < engines);
            }
        });
    }
}

/// A wait ends at a wake of its task that brought nothing, and the pass over nothing calls no
/// section.
#[test]
fn a_wait_ends_at_every_wake_of_its_task() {
    running(|_, port, radio| {
        let clock = VirtualClock::<4>::starting_at(radio.now);
        let came = {
            let mut wait = pin!(data::wait(
                &radio.engine,
                port,
                &mut radio.net,
                Rest::Event,
                &clock
            ));
            assert!(wait.as_mut().poll(&mut cx()).is_pending());
            let Poll::Ready(came) = wait.as_mut().poll(&mut cx()) else {
                panic!("the task was woken");
            };
            came
        };
        assert!(came.is_empty());
        let rounds = port.counts().rounds;
        let rest = data::turn(&mut radio.engine, Rest::Event, came, lent!(radio, port));
        assert_eq!(rest, Rest::Event);
        assert_eq!((port.counts().rounds, radio.net.asked), (rounds, 0));
    });
}

/// A stop that answers "not yet": its indication has fallen, so the wait waits, and at the next
/// wake the machine has its turn and the stop ends.
#[test]
fn a_stop_under_way_holds_no_wait_open() {
    running(|machine, port, radio| {
        let clock = VirtualClock::<4>::starting_at(radio.now);
        port.raise(Anomaly::MacFatal);
        assert!(ready(radio, port, Rest::Event, &clock));
        port.hold_life();
        radio.heard.clear();
        let owed = step(machine, Input::NeedsStop, port, radio);
        let owed = radio.pass(port, owed);
        assert!(matches!(radio.engine.data(), EngineData::Stopped(_)));
        {
            let mut wait = pin!(data::wait(
                &radio.engine,
                port,
                &mut radio.net,
                owed,
                &clock
            ));
            assert!(wait.as_mut().poll(&mut cx()).is_pending());
            assert!(wait.as_mut().poll(&mut cx()).is_ready(), "a wake");
        }
        port.release_life();
        let _ = step(machine, Input::Turn, port, radio);
        assert!(matches!(radio.engine.data(), EngineData::Rested(_)));
        assert!(!ready(radio, port, Rest::Event, &clock));
    });
}

/// Whether a wait, begun and let go, ends at once.
fn ready<'id>(
    radio: &mut Radio<'_, 'id>,
    port: &mut Port<'id>,
    owed: Rest,
    clock: &VirtualClock<4>,
) -> bool {
    let wait = pin!(data::wait(&radio.engine, port, &mut radio.net, owed, clock));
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
            let came = Came::poll(port, &mut radio.net, &mut cx(), radio.now);
            assert!(came.port.needs_stop.is_raised());
            radio.heard.clear();
            radio.events.0.clear();
            let _ = step(machine, Input::NeedsStop, port, radio);
            assert_eq!(radio.heard, [Heard::Interrupted], "run {run}");
            assert_eq!(
                radio.events.0,
                [DataEvent::DataLost(DataLoss::Indeterminate)]
            );
            assert!(matches!(radio.engine.data(), EngineData::Rested(_)));
            // The permit is out yet, and asks a halt.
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
            radio.runs(machine, port);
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

/// The loop of the pump's page, from a release's request with a buffer out to its end: each pass
/// is a wait, the turn and the machine's own. Nothing beside it turns the machine.
#[test]
fn the_pages_loop_ends_a_release() {
    running(|machine, port, radio| {
        radio.net.holds = true;
        radio.net.offer();
        let mut owed = radio.pass(port, Rest::Event);
        let permit = radio.permit.take().unwrap();
        radio.heard.clear();
        let release = Request::release(permit, Network::Stays, None);
        owed = owed.and(step(machine, Input::Request(release), port, radio));
        let order = radio.order.take().expect("the release ended the tokens");
        owed = owed.and(step(
            machine,
            Input::TokensEnded(order.ended()),
            port,
            radio,
        ));
        let clock = VirtualClock::<4>::starting_at(radio.now);
        let mut passes = 0;
        while radio.heard.last() != Some(&Heard::Released) {
            passes += 1;
            assert!(passes < 8, "the release ends: {:?}", radio.heard);
            let came = {
                let mut wait = pin!(data::wait(
                    &radio.engine,
                    port,
                    &mut radio.net,
                    owed,
                    &clock
                ));
                match wait.as_mut().poll(&mut cx()) {
                    Poll::Ready(came) => Some(came),
                    Poll::Pending => None,
                }
            };
            let Some(came) = came else {
                // The loop sleeps: what it waits for is the network's.
                assert!(radio.net.holds, "nobody is left to wake it");
                radio.net.answer_held();
                continue;
            };
            assert!(!came.port.needs_stop.is_raised());
            owed = data::turn(&mut radio.engine, owed, came, lent!(radio, port));
            owed = owed.and(step(machine, Input::Turn, port, radio));
        }
    });
}

type StationMover<'id> = Mover<'id, SupportedChannel<ModelCaps>>;

/// Carry `input` of the move out, the retune that it asks through the installation's machine too, and
/// the rounds that the engine is owed, to where the move rests.
fn moves<'id>(
    mover: &mut StationMover<'id>,
    mut input: mover::Input<'id, SupportedChannel<ModelCaps>>,
    machine: &mut MachineOf<'id, Port<'id>>,
    port: &mut Port<'id>,
    radio: &mut Radio<'_, 'id>,
) -> Rests<'id, SupportedChannel<ModelCaps>> {
    loop {
        let (rests, mut owed) = walk(mover, input, machine, &mut *radio.engine, port, radio.now);
        for _ in 0..4 {
            owed = radio.pass(port, owed);
        }
        match rests {
            Rests::Retune(request) => {
                let _ = step(machine, Input::Request(request), port, radio);
                let permit = radio.permit.take().expect("the retune ended");
                input = mover::Input::Ended(Ok(End::Started), permit);
            }
            // Behind a pass over the data the move has its turn: a gate over a quiet air is shut.
            Rests::Until(None) if matches!(radio.engine.gate_now(), EngineGate::Shut(_)) => {
                input = mover::Input::Turn;
            }
            rests => return rests,
        }
    }
}

/// The channels that the port tuned.
fn tuned(port: &Port<'_>) -> Vec<Channel> {
    let record = port.record().iter();
    record
        .filter_map(|programmed| match programmed {
            Programmed::Channel(channel) => Some(*channel),
            _ => None,
        })
        .collect()
}

/// An absence of the station's, over the engine and the installation's machine: it begins behind the
/// frame that is on the air, nothing for its access point goes on the other channel, and at its time
/// the radio is home and what waited goes.
#[test]
fn a_station_goes_away_and_the_radio_comes_home() {
    running(|machine, port, radio| {
        let Some(Permit::Live(Live::Running(permit))) = radio.permit.take() else {
            panic!("the controller has its permit");
        };
        let mut place = MaybeUninit::uninit();
        let mover = StationMover::place(&mut place);
        radio.net.offer();
        let _ = radio.pass(port, Rest::Event);
        assert_eq!(port.published().len(), 1, "it is on the air");

        let order = Move::Station {
            to: permitted(6),
            window: Window {
                not_before: radio.now,
                not_after: Instant::from_micros(500),
            },
            back: Instant::from_micros(5_000),
        };
        let stands = Stands {
            permit,
            on: permitted(1),
        };
        let input = mover::Input::Order(order, stands);
        let rests = moves(mover, input, machine, port, radio);
        assert!(matches!(rests, Rests::Until(None)), "the air is not quiet");
        port.set_air(BEST_EFFORT, Air::Ack);
        let _ = radio.pass(port, Rest::Event);
        let rests = moves(mover, mover::Input::Turn, machine, port, radio);
        let Rests::Away { back, .. } = rests else {
            panic!("the station is away: {rests:?}");
        };
        assert_eq!(tuned(port).last(), Some(&permitted(6).channel()));
        radio.net.offer();
        let _ = radio.pass(port, Rest::Event);
        assert_eq!(port.published().len(), 1, "nothing goes there");

        radio.now = back;
        let rests = moves(mover, mover::Input::Turn, machine, port, radio);
        let Rests::Ended(MoveEnd::Moved {
            next_beacon: None,
            stands,
        }) = rests
        else {
            panic!("the radio is home: {rests:?}");
        };
        assert_eq!(stands.on, permitted(1));
        assert_eq!(tuned(port).last(), Some(&channel()));
        assert_eq!(port.published().len(), 2, "what waited goes");
        assert_eq!(port.counts().gates_used_open, 0);
    });
}

/// The port fails the retune: the radio stops, and the move ends with the permit of the next run.
#[test]
fn a_move_whose_retune_fails_ends_with_the_radios_stop() {
    running(|machine, port, radio| {
        let Some(Permit::Live(Live::Running(permit))) = radio.permit.take() else {
            panic!("the controller has its permit");
        };
        let mut place = MaybeUninit::uninit();
        let mover = StationMover::place(&mut place);
        port.set_air(BEST_EFFORT, Air::Ack);
        port.fail_retune();
        let order = Move::Home {
            to: permitted(6),
            window: Window {
                not_before: radio.now,
                not_after: radio.now,
            },
        };
        let stands = Stands {
            permit,
            on: permitted(1),
        };
        let now = radio.now;
        let input = mover::Input::Order(order, stands);
        let (rests, _) = walk(mover, input, machine, &mut *radio.engine, port, now);
        assert!(matches!(rests, Rests::Until(None)));
        let _ = radio.pass(port, Rest::Round);
        let (rests, _) = walk(
            mover,
            mover::Input::Turn,
            machine,
            &mut *radio.engine,
            port,
            now,
        );
        let Rests::Retune(request) = rests else {
            panic!("the gate is shut: {rests:?}");
        };
        radio.fails = true;
        let _ = step(machine, Input::Request(request), port, radio);
        let permit = radio.permit.take().expect("the retune ended");
        let why = Unreached::RetuneFailed(RetuneCause::Channel);
        let input = mover::Input::Ended(Err(why), permit);
        let (rests, _) = walk(mover, input, machine, &mut *radio.engine, port, now);
        let Rests::Ended(MoveEnd::Failed(_, Permit::Live(Live::Stopped(_)))) = rests else {
            panic!("the radio stopped: {rests:?}");
        };
        assert!(matches!(radio.engine.data(), EngineData::Rested(_)));
    });
}

/// The port needs a stop right behind the retune of a move: the machine lends no proof any more, so the
/// gate does not open on the other channel, and the move is given up with the permit that asks a halt.
#[test]
fn a_move_over_an_interrupted_run_opens_no_gate() {
    running(|machine, port, radio| {
        let Some(Permit::Live(Live::Running(permit))) = radio.permit.take() else {
            panic!("the controller has its permit");
        };
        let mut place = MaybeUninit::uninit();
        let mover = StationMover::place(&mut place);
        port.set_air(BEST_EFFORT, Air::Ack);
        let now = radio.now;
        let order = Move::Home {
            to: permitted(6),
            window: Window {
                not_before: now,
                not_after: now,
            },
        };
        let stands = Stands {
            permit,
            on: permitted(1),
        };
        let mut input = mover::Input::Order(order, stands);
        let request = loop {
            let (rests, _) = walk(mover, input, machine, &mut *radio.engine, port, now);
            if let Rests::Retune(request) = rests {
                break request;
            }
            let _ = radio.pass(port, Rest::Round);
            input = mover::Input::Turn;
        };
        let _ = step(machine, Input::Request(request), port, radio);
        let permit = radio.permit.take().expect("the retune ended");
        let _ = step(machine, Input::NeedsStop, port, radio);
        assert_eq!(radio.heard.last(), Some(&Heard::Interrupted));

        let input = mover::Input::Ended(Ok(End::Started), permit);
        let (rests, _) = walk(mover, input, machine, &mut *radio.engine, port, now);
        let Rests::Ended(MoveEnd::GivenUp(permit)) = rests else {
            panic!("the run is over: {rests:?}");
        };
        assert!(matches!(radio.engine.gate_now(), EngineGate::Shut(_)));
        assert!(machine.live(&permit).is_none());
        let halt = Request::halt(Live::Running(permit), None);
        let _ = step(machine, Input::Request(halt), port, radio);
        assert_eq!(radio.heard.last(), Some(&Heard::Halted));
    });
}

/// The parties beside the engine and the controller: nobody has anything to end.
struct Idle;

impl Beside for Idle {
    fn stop_network(&mut self) {}
    fn end_binding(&mut self) {}
    fn held(&mut self, _: Waited) {}
}

type LaneChannel = SupportedChannel<ModelCaps>;

/// A radio's level that serves its lane, and the controller at the other end of it.
struct Lane<'a, 'e, 'place, 'lane, 'id> {
    level: Level<'a, 'place, 'lane, 'id, Port<'id>>,
    controller: ControllerEnd<'place, 'lane, LaneChannel>,
    port: &'a mut Port<'id>,
    radio: Radio<'e, 'id>,
    until: Option<Instant>,
    released: Option<Released<'id>>,
}

/// What came up, by its word.
type CameUp<'lane> = Vec<RadioEnded<RadioTicket<'lane>>>;

impl<'lane, 'id> Lane<'_, '_, '_, 'lane, 'id> {
    /// One look into the lane.
    fn serve(&mut self, came: radio::Came) {
        let mut others = Others {
            parties: Idle,
            end: |_| {},
            room: |_| {},
        };
        let served = radio::serve(
            &mut self.level,
            came,
            &mut *self.radio.engine,
            lent!(self.radio, self.port),
            &mut others,
            &mut cx(),
        );
        self.until = served.until;
        self.released = self.released.take().or(served.released);
        let _ = self.radio.pass(self.port, served.data);
    }

    /// `came`, and as many passes as a gate over a quiet air needs: what the controller reads then.
    fn passes(&mut self, came: radio::Came) -> CameUp<'lane> {
        self.serve(came);
        for _ in 0..4 {
            self.serve(radio::Came::Turn);
        }
        std::iter::from_fn(|| self.controller.take()).collect()
    }

    fn asked(&mut self, command: RadioCommand<RadioTicket<'lane>, LaneChannel>) -> CameUp<'lane> {
        self.controller.send(command);
        self.passes(radio::Came::Turn)
    }

    fn runs(&mut self, tickets: RadioTickets<RadioTicket<'lane>>) -> RadioTicket<'lane> {
        let RadioTickets { asks, runs } = tickets;
        let on = permitted(1);
        let run = RadioCommand::Run { asks, runs, on };
        let Ok([RadioEnded::Answer(asks, RadioAnswer::Started)]) =
            <[_; 1]>::try_from(self.asked(run))
        else {
            panic!("the radio runs");
        };
        assert!(matches!(self.radio.engine.gate_now(), EngineGate::Open(_)));
        assert!(matches!(self.radio.engine.data(), EngineData::Flowing(_)));
        asks
    }
}

/// The run's end in front of the answer that `is`: both tickets.
fn over<'lane>(
    came: CameUp<'lane>,
    is: impl FnOnce(RadioAnswer) -> bool,
) -> RadioTickets<RadioTicket<'lane>> {
    let Ok([RadioEnded::RunOver(runs), RadioEnded::Answer(asks, answer)]) =
        <[_; 2]>::try_from(came)
    else {
        panic!("the run is over, and what ended it is told");
    };
    assert!(is(answer), "{answer:?}");
    RadioTickets { asks, runs }
}

/// A stopped radio with its lane, for `body`, which brings the two tickets home. The lane is whole
/// behind it.
fn on_the_lane(
    body: impl for<'lane, 'id> FnOnce(
        &mut Lane<'_, '_, '_, 'lane, 'id>,
        RadioTickets<RadioTicket<'lane>>,
    ) -> RadioTickets<RadioTicket<'lane>>,
) {
    let mut ground = EngineGround::new();
    let mut circulation = Circulation::<RadioWord<LaneChannel>, RadioEndWord, RADIO_TICKETS>::new();
    let circulation = &mut circulation;
    let future = pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, permitted(1));
            for category in WmmAccessCategory::ALL {
                port.set_air(category, Air::Ack);
            }
            let rate = port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
            let engine = StationEngine::place(
                ground.lay(),
                8,
                ReceivePolicy {
                    late: LATE,
                    first: Duration::from_millis(60),
                    gap: Duration::from_millis(100),
                    reassembly: Duration::from_millis(500),
                },
                (
                    address(OWN),
                    InterfacePolicy {
                        bss: BssData::unknown(),
                        agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                    },
                ),
                install.data,
                install.gate,
                &mut [] as &mut [FragmentContext; 0],
            );
            let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
            let (machine, live) =
                MachineOf::<Port<'_>>::place(&mut machine, install.stopped, install.right);
            let radio = Radio {
                engine,
                net: Net::default(),
                rates: OneRate(rate),
                events: Events::default(),
                told: Controller::default(),
                now: Instant::from_micros(1),
                order: None,
                permit: None,
                heard: Vec::new(),
                fails: false,
            };
            generation(async |grant| {
                let Circulating {
                    send,
                    receive,
                    raise,
                    take,
                    tickets,
                } = circulation.split(grant);
                let mut keeper = MaybeUninit::uninit();
                let mut end = RadioEnd {
                    commands: receive,
                    ends: raise,
                };
                let mut lane = Lane {
                    level: Level {
                        keeper: Keeper::place(&mut keeper, live),
                        mover: StationMover::place(&mut mover),
                        machine,
                        lane: &mut end,
                    },
                    controller: ControllerEnd {
                        commands: send,
                        ends: take,
                    },
                    port: &mut port,
                    radio,
                    until: None,
                    released: None,
                };
                let tickets = body(&mut lane, RadioTickets::of(tickets));
                let Lane { controller, .. } = lane;
                let _whole = Circulation::reunite(
                    Ends {
                        send: controller.commands,
                        receive: end.commands,
                        take: controller.ends,
                    },
                    tickets.into_lane(),
                );
            })
            .await;
        }
    ));
    let Poll::Ready(()) = core::future::Future::poll(future, &mut cx()) else {
        panic!("the test waits for nothing");
    };
}

/// The port needs a stop in the middle of an absence: both tickets are home long before the absence
/// would be over, and the radio runs again by them. Then it halts and the installation goes.
#[test]
fn a_run_that_ends_in_an_absence_brings_both_tickets_home_at_once() {
    on_the_lane(|lane, tickets| {
        let RadioTickets { asks, runs } = tickets;
        // No run is there to move.
        let away = |now| Move::Station {
            to: permitted(6),
            window: Window {
                not_before: now,
                not_after: Instant::from_micros(500),
            },
            back: Instant::from_micros(5_000),
        };
        let now = lane.radio.now;
        let mut came = lane.asked(RadioCommand::Move(asks, away(now)));
        let Some(RadioEnded::Answer(asks, RadioAnswer::NotMoved(NotMoved::NoRun))) = came.pop()
        else {
            panic!("there is no run");
        };
        let asks = lane.runs(RadioTickets { asks, runs });

        assert!(lane.asked(RadioCommand::Move(asks, away(now))).is_empty());
        assert_eq!(lane.until, Some(Instant::from_micros(5_000)));
        assert_eq!(tuned(lane.port).last(), Some(&permitted(6).channel()));
        lane.port.raise(Anomaly::MacFatal);
        let interrupted = NotMoved::Failed(Unreached::Interrupted);
        let tickets = over(lane.passes(radio::Came::NeedsStop), |answer| {
            answer == RadioAnswer::NotMoved(interrupted)
        });
        assert!(lane.until.is_none());
        assert!(matches!(lane.radio.engine.data(), EngineData::Rested(_)));

        let asks = lane.runs(tickets);
        assert_eq!(tuned(lane.port).last(), Some(&channel()));
        let tickets = over(lane.asked(RadioCommand::Halt(asks)), |answer| {
            answer == RadioAnswer::Halted
        });
        let RadioTickets { asks, runs } = tickets;
        let mut came = lane.asked(RadioCommand::Release(asks, Network::Stays));
        let Some(RadioEnded::Answer(asks, RadioAnswer::Released)) = came.pop() else {
            panic!("the installation is released");
        };
        assert!(lane.released.is_some());
        RadioTickets { asks, runs }
    });
}

/// A run that ends by itself with nothing asked gives its own ticket back alone, and a move whose
/// retune fails both. An absence that nothing disturbs is told once the radio is home.
#[test]
fn each_end_of_a_run_is_told_once_and_a_move_as_it_is_home() {
    on_the_lane(|lane, tickets| {
        let asks = lane.runs(tickets);
        let away = Move::Station {
            to: permitted(6),
            window: Window {
                not_before: lane.radio.now,
                not_after: Instant::from_micros(500),
            },
            back: Instant::from_micros(5_000),
        };
        assert!(lane.asked(RadioCommand::Move(asks, away)).is_empty());
        lane.radio.now = Instant::from_micros(5_000);
        let mut came = lane.passes(radio::Came::Turn);
        let Some(RadioEnded::Answer(asks, RadioAnswer::Moved { next_beacon: None })) = came.pop()
        else {
            panic!("the radio is home");
        };
        assert_eq!(tuned(lane.port).last(), Some(&channel()));

        lane.port.raise(Anomaly::MacFatal);
        let mut came = lane.passes(radio::Came::NeedsStop);
        let Some(RadioEnded::RunOver(runs)) = came.pop() else {
            panic!("the run is over");
        };
        assert!(came.is_empty());

        let asks = lane.runs(RadioTickets { asks, runs });
        lane.port.fail_retune();
        let home = Move::Home {
            to: permitted(6),
            window: Window {
                not_before: lane.radio.now,
                not_after: lane.radio.now,
            },
        };
        let failed = NotMoved::Failed(Unreached::RetuneFailed(RetuneCause::Channel));
        over(lane.asked(RadioCommand::Move(asks, home)), |answer| {
            answer == RadioAnswer::NotMoved(failed)
        })
    });
}
