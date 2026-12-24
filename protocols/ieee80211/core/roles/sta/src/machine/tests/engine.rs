//! The station and the data engine together, over the model port: every frame
//! the station hears comes through the engine, and every key and link it asks
//! for is the engine's, and so is every frame it sends.

use super::*;
use core::cell::RefCell;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, GateNow, PortPools, PortRate, PortRates, RadioPort, Received,
    RetryPlan, RxMetadata, StartPoll, TxPort,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    ClientEvent, CopyPermit, DataPlace, EngineOfStation, EthernetSpan, FlowingData,
    FragmentContext, FrameOf, GroupKeyPlace, InterfacePolicy, KeyPlace, LendPermit, NewKey,
    NewLink, Part, Peer as At, PeerPlace, Rates, ReceivePolicy, Room, RxRefusals, StationLink,
    Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, More, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::plane::{AggregateRates, BssData, PpduPlan, RateLesson};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelCaps,
    ModelLent, ModelPort, ModelRoom, StationModel,
};
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;
use std::collections::VecDeque;

type Port<'m> = ModelPort<'m, StationModel, MODEL_PLACES, Frame, TxList<1>>;
type StationEngine<'m> = EngineOfStation<
    'm,
    Port<'m>,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    { MODEL_PLACES - 1 },
>;

type StationPart<'m> = Part<
    'm,
    Port<'m>,
    oer_protocols_ieee80211_contracts_lower_mac::Station,
    1,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    { MODEL_PLACES - 1 },
>;

/// An Ethernet header's octets.
const ETHERNET: usize = oer_protocols_ieee802_wire::ethernet::HEADER_LEN;
/// The octets of a frame behind its Ethernet header at most.
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;

/// The network: an MSDU is its tag, which fills its payload. It answers a grant at once.
#[derive(Default)]
struct Net {
    linked: bool,
    waiting: VecDeque<u8>,
    raised: bool,
    answers: VecDeque<Answer<ModelRoom, 1, MSDU>>,
    /// The MSDUs that ended here, written in a buffer or without a link.
    home: Vec<u8>,
    /// The Ethernet frames it received.
    received: Vec<Vec<u8>>,
}

const HOST: [u8; 6] = [2, 0, 0, 0, 0, 0x20];
const FRAMES: [[u8; 34]; 8] = {
    let mut frames = [[0; 34]; 8];
    let mut tag = 0;
    while tag < 8 {
        let mut frame = [tag as u8; 34];
        let mut at = 0;
        while at < 6 {
            frame[at] = HOST[at];
            frame[6 + at] = LOCAL[at];
            at += 1;
        }
        frame[12] = 0x08;
        frame[13] = 0;
        frames[tag] = frame;
        tag += 1;
    }
    frames
};

impl Net {
    /// MSDU `tag` is offered: it waits here for a buffer, or has no link and ends.
    fn offer(&mut self, tag: u8) {
        if self.linked {
            self.waiting.push_back(tag);
            self.raised = true;
        } else {
            self.home.push(tag);
        }
    }
}

impl Receives<ModelLent, 1> for Net {
    fn round_begins(&mut self) {}
    fn room(&self, _peer: At<1>) -> Room {
        Room::new(0, 8)
    }
    fn lent(&mut self, _peer: At<1>, _permit: LendPermit, _unit: ModelLent, _frame: EthernetSpan) {
        unreachable!("the network takes copies");
    }
    fn copied(&mut self, _peer: At<1>, _permit: CopyPermit, frame: &[u8]) {
        self.received.push(frame.to_vec());
    }
}

impl Sends<ModelRoom, 1, MSDU> for Net {
    /// A station's frames to a group go to its access point.
    const GROUP_FRAMES: u8 = 0;

    fn linked(&mut self, _peer: At<1>, _station: Eui48) {
        self.linked = true;
    }
    fn left(&mut self, _peer: At<1>) {
        self.linked = false;
        self.home.extend(self.waiting.drain(..));
    }
    fn raised(&mut self) -> QueueSet<1> {
        let mut raised = QueueSet::EMPTY;
        if core::mem::take(&mut self.raised) {
            raised.insert(QueueId::of_tid(WmmUserPriority::UP0));
        }
        raised
    }
    fn grant(&mut self, mut grant: Grant<ModelRoom, 1, MSDU>) {
        let answer = match self.waiting.pop_front() {
            None => grant.unused(),
            Some(tag) => {
                let frame = &FRAMES[usize::from(tag)];
                grant.frame()[..frame.len()].copy_from_slice(frame);
                self.home.push(tag);
                let more = if self.waiting.is_empty() {
                    More::No
                } else {
                    More::Yes
                };
                let payload = Length::new(frame.len() - ETHERNET).unwrap();
                grant.written(payload, more)
            }
        };
        self.answers.push_back(answer);
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, 1, MSDU>> {
        self.answers.pop_front()
    }
}

/// One rate for every single; nothing aggregates.
struct OneRate<'m>(PortRate<'m, ModelCaps>);

impl<'m> Rates<'m, ModelCaps> for OneRate<'m> {
    fn aggregate<const PEERS: usize>(
        &mut self,
        _plan: PpduPlan<PEERS>,
    ) -> Option<AggregateRates<'m, ModelCaps>> {
        None
    }
    fn single<const PEERS: usize>(
        &mut self,
        _plan: PpduPlan<PEERS>,
    ) -> RetryPlan<PortRate<'m, ModelCaps>> {
        RetryPlan::new(oer_protocols_ieee80211_contracts_lower_mac::RetryStage {
            rate: self.0,
            transmissions: core::num::NonZeroU8::MIN,
            protection: oer_protocols_ieee80211_contracts_lower_mac::Protection::None,
        })
    }
    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        _peer: At<PEERS>,
        _lesson: RateLesson<A, B, D>,
        _now: Instant,
    ) {
    }
}

/// What the engine told, for the station.
#[derive(Default)]
struct Controller(VecDeque<EngineTold>);

impl<'m> Told<'m> for Controller {
    fn gate_closed(&mut self) {}
    fn key_ended<const PEERS: usize>(&mut self, _peer: At<PEERS>, end: KeyWritten) {
        self.0.push_back(EngineTold::KeyEnded(end));
    }
    fn group_heard<const PEERS: usize>(&mut self, _peer: At<PEERS>, key_id: GroupKeyId) {
        self.0.push_back(EngineTold::GroupHeard(key_id));
    }
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        _of: FrameOf<PEERS>,
        frame: &Received<'_, M>,
    ) {
        self.0.push_back(EngineTold::Frame(
            frame.bytes.to_vec(),
            *frame.meta.common(),
        ));
    }
    fn client<const PEERS: usize>(&mut self, _event: ClientEvent<PEERS>) {}
    fn tid_named<const PEERS: usize>(
        &mut self,
        _peer: At<PEERS>,
        _tid: WmmUserPriority,
        _number: SequenceNumber,
    ) {
    }
}

struct LeastBackoff;

impl BackoffSource for LeastBackoff {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// The losses and refusals the engine reported.
#[derive(Default)]
struct Losses(Vec<DataEvent>);

impl EventSink<DataEvent> for Losses {
    fn event(&mut self, event: DataEvent) {
        self.0.push(event);
    }
}

/// The engine over the model port, as a composition holds them.
struct Meeting<'e, 'm> {
    engine: &'e mut StationEngine<'m>,
    port: Port<'m>,
    net: Net,
    rates: OneRate<'m>,
    told: Controller,
    losses: Losses,
    /// The MSDUs the network offers as the link is handed over: between the
    /// association and any key.
    at_handover: Vec<u8>,
    /// The world's blocks of the frames that the engine has in the port's.
    blocks: VecDeque<Block>,
}

macro_rules! turn {
    ($meeting:expr, $now:expr) => {
        Turn {
            port: &mut $meeting.port,
            network: &mut $meeting.net,
            rates: &mut $meeting.rates,
            events: &mut $meeting.losses,
            told: &mut $meeting.told,
            draws: &mut LeastBackoff,
            now: $now,
        }
    };
}

/// The flowing data of the engine.
fn flowing<'a, 'm>(
    engine: &'a mut StationEngine<'m>,
) -> FlowingData<'a, StationEngine<'m>, StationPart<'m>> {
    match engine.data() {
        DataPlace::Flowing(flowing) => flowing,
        DataPlace::Stopped(_) | DataPlace::Rested(_) => panic!("the data flows"),
    }
}

/// Act on the engine's linked access point.
macro_rules! linked {
    ($meeting:expr, |$linked:ident| $act:expr) => {{
        let mut data = flowing($meeting.engine);
        let PeerPlace::Linked(mut $linked) = data.access_point() else {
            panic!("the access point is linked");
        };
        $act
    }};
}

impl<'m> Meeting<'_, 'm> {
    /// Whether each of the port's group key places holds a key.
    fn group_places(&self) -> [bool; 2] {
        let station = self
            .port
            .interface_state::<oer_protocols_ieee80211_contracts_lower_mac::Station>();
        station.groups
    }

    /// `frame` comes from the air.
    fn hear(&mut self, now: Instant, frame: &[u8]) {
        let protected = frame[1] & 0x40 != 0;
        if protected {
            let _ = self.port.begin_protected(frame, meta());
            self.port.end_protected();
        } else {
            self.port.land(frame, meta());
        }
        let _ = self.engine.received(&mut turn!(self, now));
    }

    /// The chains on the air end, and what waits goes.
    fn end_chains(&mut self, now: Instant) {
        for _ in 0..4 {
            let _ = self.engine.transmitted(&mut turn!(self, now));
        }
    }

    fn offer(&mut self, now: Instant, tag: u8) {
        self.net.offer(tag);
        let _ = self.engine.offered(&mut turn!(self, now));
        self.end_chains(now);
    }

    /// The network's MPDUs that went on the air: each its tag, whether it was
    /// protected and its packet number.
    fn went(&self) -> Vec<(u8, bool, u8)> {
        self.port
            .published()
            .iter()
            .flat_map(|publication| &publication.frames)
            .filter(|frame| {
                let snap = if frame[1] & 0x40 != 0 { 32 } else { 24 };
                frame[0] == 0x08 && frame.get(snap + 6..snap + 8) == Some(&[0x08, 0x00][..])
            })
            .map(|frame| {
                let protected = frame[1] & 0x40 != 0;
                let number = if protected { frame[24] } else { 0 };
                (*frame.last().unwrap(), protected, number)
            })
            .collect()
    }

    /// The EAPOL that went on the air: whether it was protected, and its packet number.
    fn eapol(&self) -> Vec<(bool, u8)> {
        self.port
            .published()
            .iter()
            .flat_map(|publication| &publication.frames)
            .filter_map(|frame| {
                let protected = frame[1] & 0x40 != 0;
                let snap = if protected { 32 } else { 24 };
                let eapol =
                    frame[0] == 0x08 && frame.get(snap + 6..snap + 8) == Some(&[0x88, 0x8e][..]);
                eapol.then_some((protected, if protected { frame[24] } else { 0 }))
            })
            .collect()
    }

    fn refusals(&mut self) -> RxRefusals {
        flowing(self.engine).refusals()
    }

    fn is_linked(&mut self) -> bool {
        matches!(flowing(self.engine).access_point(), PeerPlace::Linked(_))
    }
}

impl DataEngine for Meeting<'_, '_> {
    fn link(&mut self, now: Instant, action: crate::link::LinkAction<Caps>) {
        use crate::link::{LinkAction, LinkHandover};
        match action {
            LinkAction::HandOver(LinkHandover { data, .. }) => {
                let link = StationLink {
                    // The same link at the model's capabilities.
                    bss: BssData {
                        edca: SupportedEdca::new(data.bss.edca.get()).unwrap(),
                        protection: data.bss.protection,
                        color: data.bss.color,
                        own: data.bss.own,
                    },
                    link: NewLink {
                        data: data.peer,
                        first: SequenceNumber::ZERO,
                    },
                };
                {
                    let mut data = flowing(self.engine);
                    let PeerPlace::Free(free) = data.access_point() else {
                        panic!("no link is there");
                    };
                    let _ = free.link(link, Carrying::Held, &mut turn!(self, now));
                }
                let went = self.went().len();
                for tag in core::mem::take(&mut self.at_handover) {
                    self.offer(now, tag);
                }
                assert_eq!(self.went().len(), went, "a link is held at its hand-over");
            }
            LinkAction::Hold => {
                let _ = linked!(self, |linked| linked.hold(&mut turn!(self, now)));
            }
            LinkAction::Release => {
                let _ = linked!(self, |linked| linked.release(&mut turn!(self, now)));
                self.end_chains(now);
            }
            LinkAction::Return => {
                let mut data = flowing(self.engine);
                let PeerPlace::Linked(linked) = data.access_point() else {
                    panic!("the access point is linked");
                };
                let _ = linked.unlink(&mut turn!(self, now));
            }
            LinkAction::Edca(_) => {
                panic!("the test's network asks for none");
            }
        }
    }

    fn install_pairwise(
        &mut self,
        now: Instant,
        peer: oer_protocols_ieee802_wire::IndividualAddress,
        key: Ccmp128Key,
    ) {
        linked!(self, |linked| {
            let key = NewKey {
                peer,
                key,
                step: oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpPacketNumberStep::ONE,
            };
            let _ = match linked.key() {
                KeyPlace::Empty(empty) => empty.install(key, &mut turn!(self, now)),
                KeyPlace::Installed(installed) => installed.renew(key, &mut turn!(self, now)),
                KeyPlace::Writing(_) => panic!("one write at a time"),
            };
        });
    }

    fn install_group(&mut self, key_id: GroupKeyId, key: &Ccmp128Key, received: CcmpPacketNumber) {
        linked!(self, |linked| {
            let GroupKeyPlace::Empty(empty) = linked.group_key(key_id) else {
                panic!("the ID is free, and a place");
            };
            empty.install(key, received, &mut self.port);
        });
    }

    fn raise_group(&mut self, key_id: GroupKeyId, used: CcmpPacketNumber) {
        linked!(self, |linked| {
            let GroupKeyPlace::Installed(installed) = linked.group_key(key_id) else {
                panic!("the key is installed");
            };
            installed.raise(used);
        });
    }

    fn remove_group(&mut self, now: Instant, key_id: GroupKeyId) {
        linked!(self, |linked| {
            let GroupKeyPlace::Installed(installed) = linked.group_key(key_id) else {
                panic!("the key is installed");
            };
            let _ = installed.remove(&mut turn!(self, now));
        });
    }

    fn command(&mut self, now: Instant, command: StationCommand<(), Block>) {
        let StationCommand::Frame(ticket, mut given) = command else {
            panic!("the test's network has no agreements");
        };
        // The world's block is of no port: the frame goes in one of this port's.
        let order = *given.order();
        let mpdu = given.mpdu().to_vec();
        self.blocks.push_back(given.into_block());
        let block = self.port.lend_block().expect("a buffer is free");
        let Ok(frame) = GivenFrame::encode(block, order, |octets| {
            octets[..mpdu.len()].copy_from_slice(&mpdu);
            Some(mpdu.len())
        }) else {
            panic!("it is as long");
        };
        let command = StationCommand::Frame(ticket, frame);
        let _ = self.engine.command(command, &mut turn!(self, now));
        self.end_chains(now);
        while let Some(end) = self.engine.ended(&mut self.port) {
            let StationEnd::Frame(ticket, end, block) = end else {
                panic!("a frame's");
            };
            self.port.block_unused(block);
            let home = self.blocks.pop_front().expect("one frame at a time");
            let end = StationEnd::Frame(ticket, end, home);
            self.told.0.push_back(EngineTold::Ended(end));
        }
    }

    fn told(&mut self) -> Option<EngineTold> {
        self.told.0.pop_front()
    }
}

/// Run `body` over a running model installation, its gate open, its engine
/// flowing with no link.
fn meeting<R>(body: impl FnOnce(&mut Meeting<'_, '_>) -> R) -> R {
    let body = RefCell::new(Some(body));
    let future = core::pin::pin!(branded(
        async |mint: Mint<'_, PortPools<StationModel>>, _grant| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, channel::<ModelCaps>(1));
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let starting = port.start(install.stopped, channel::<ModelCaps>(6), Instant::EPOCH);
            let Ok(StartPoll::Running(_running, live)) =
                port.poll_start(starting, &mut cx, Instant::EPOCH)
            else {
                panic!("the model starts at once");
            };
            let rate = port
                .rate(PhyRate::Legacy(LegacyRate::Ofdm24M))
                .expect("the model has the rate");
            let policy = ReceivePolicy {
                late: Duration::from_millis(10),
                gap: Duration::from_millis(100),
                reassembly: Duration::from_millis(500),
            };
            let mut slot = MaybeUninit::uninit();
            let engine = StationEngine::place(
                &mut slot,
                8,
                policy,
                (
                    oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
                    InterfacePolicy {
                        bss: BssData::unknown(),
                        agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                    },
                ),
                install.data,
                install.gate,
                &mut [] as &mut [FragmentContext; 0],
            );
            let DataPlace::Rested(data) = engine.data() else {
                panic!("a new engine's data rests");
            };
            let _ = data.flows();
            let mut meeting = Meeting {
                engine,
                port,
                net: Net::default(),
                rates: OneRate(rate),
                told: Controller::default(),
                losses: Losses::default(),
                at_handover: Vec::new(),
                blocks: VecDeque::new(),
            };
            let ((), _) =
                flowing(meeting.engine).gate(&mut turn!(meeting, Instant::EPOCH), |gate, port| {
                    let GateNow::Shut(shut) = gate else {
                        panic!("the gate is shut");
                    };
                    let _open = shut.open(port, &live);
                });
            let body = body.borrow_mut().take().expect("one installation");
            body(&mut meeting)
        }
    ));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(result) => result,
        core::task::Poll::Pending => panic!("the installation awaits nothing"),
    }
}

impl World<'_> {
    /// `frame` comes from the air to `engine`, and both run on.
    fn hears(&mut self, now: Instant, frame: &[u8], engine: &mut Meeting<'_, '_>) {
        engine.hear(now, frame);
        self.run_over(now, Some(engine));
    }

    /// Run until the next deadline, over `engine`.
    fn advance_over(&mut self, engine: &mut Meeting<'_, '_>) {
        let next = [self.station.poll_deadline(), self.arbiter.poll_deadline()]
            .into_iter()
            .flatten()
            .min()
            .expect("a machine waits for a deadline");
        self.input(next, StaInput::Tick);
        self.run_over(next, Some(engine));
    }

    /// Join the test network through `engine` from `from` ms on, up to its
    /// Association Response 31 ms later.
    fn join_over(
        &mut self,
        from: u32,
        engine: &mut Meeting<'_, '_>,
        beacon: &[u8],
        response: &[u8],
    ) {
        self.command(at(from), 1, StaCommand::Connect).unwrap();
        self.run_over(at(from), Some(engine));
        self.advance_over(engine);
        self.hears(at(from + 13), beacon, engine);
        self.advance_over(engine);
        let request = self
            .frames
            .iter()
            .rev()
            .find(|frame| frame[0] & 0xfc == 0xb0);
        let answer = answer_authentication(request.unwrap(), 0).unwrap();
        self.hears(at(from + 30), &answer, engine);
        self.hears(at(from + 31), response, engine);
    }
}

/// A data MPDU of the access point's for the station, of `number`, whose
/// payload is `tag`.
fn from_access_point(number: u16, tag: u8) -> Vec<u8> {
    let mut frame = eapol_frame(&[tag; 20]);
    frame[16..22].copy_from_slice(&HOST);
    frame[22..24].copy_from_slice(&(number << 4).to_le_bytes());
    frame[30..32].copy_from_slice(&[0x08, 0]);
    frame
}

/// The keys of the test network's handshake with the station.
fn handshake_keys() -> oer_protocols_ieee80211_core_security_rsn::Ptk {
    Pmk::from_bytes(PMK).derive_ptk(
        oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
        oer_protocols_ieee80211_core_security_rsn::PtkContext {
            authenticator_address: Eui48::new(BSSID),
            supplicant_address: Eui48::new(LOCAL),
            authenticator_nonce: ANONCE,
            supplicant_nonce: SNONCE,
        },
    )
}

fn message1() -> Vec<u8> {
    let message = oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame::<512>::message1(
        oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        ANONCE,
    )
    .unwrap();
    eapol_frame(message.as_bytes())
}

/// A protected network, from the association to the leave: the handshake's
/// EAPOL reaches the station through the held link; what the network offers
/// meanwhile waits and goes under the key alone; open data before the key is
/// nobody's; a renewal of the group key and a repeated Message 3 change no
/// pairwise key; and the leave leaves the port without a key.
#[test]
fn a_protected_link_carries_the_handshake_then_data_under_its_key_alone() {
    meeting(|engine| {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            engine.at_handover = std::vec![1, 2];
            world.join_over(0, engine, &wpa2_beacon(), &association_response(0));
            assert!(engine.is_linked());
            // Open data on the protected link, and data under a key that is
            // not there.
            engine.hear(at(31), &from_access_point(1, 0x41));
            engine.hear(at(31), &protected_received(from_access_point(2, 0x42), 1));
            assert_eq!(engine.net.received, [[0_u8; 0]; 0]);
            world.hears(at(32), &message1(), engine);
            assert_eq!(
                world.frames.last().unwrap()[1] & 0x40,
                0,
                "Message 2 is open"
            );
            engine.offer(at(32), 3);
            assert_eq!(engine.went(), []);
            assert!(engine.net.home.is_empty());
            let ptk = handshake_keys();
            world.hears(at(33), &retry_message3(&ptk, 2, 0x99), engine);
            assert!(world.station.is_connected());
            // All three went, in their order, each under the key.
            assert_eq!(engine.went(), [(1, true, 1), (2, true, 2), (3, true, 3)]);
            assert_eq!(engine.net.home, [1, 2, 3]);
            assert!(engine.losses.0.is_empty());
            let pairwise = engine.port.pairwise_installed();
            assert!(pairwise.is_some());

            // Data both ways.
            engine.offer(at(40), 4);
            assert_eq!(engine.went().last(), Some(&(4, true, 4)));
            engine.hear(at(40), &protected_received(from_access_point(3, 0x43), 1));
            assert_eq!(engine.net.received.len(), 1);
            engine.hear(at(40), &from_access_point(4, 0x44));
            assert_eq!(engine.net.received.len(), 1);
            // Two in the open, and one that no key could verify.
            assert_eq!(engine.refusals().unverified, 3);

            // The group key is renewed, and answered under the pairwise key.
            world.hears(at(50), &group_message1(&ptk, 3, 2), engine);
            assert_eq!(
                engine.eapol(),
                [(false, 0), (false, 0), (true, 5)],
                "Messages 2 and 4 in the open, and Group Message 2"
            );
            assert_eq!(engine.group_places(), [true, true]);
            // The first group frame under the new key ends the old one.
            let mut frame = protected_received(from_access_point(5, 0x45), 1);
            frame[4..10].fill(0xff);
            frame[27] |= 2 << 6;
            engine.hear(at(50), &frame);
            world.run_over(at(50), Some(engine));
            assert_eq!(engine.net.received.len(), 2);
            assert_eq!(engine.group_places(), [false, true]);
            // A Message 3 again under a larger counter: Message 4 again, and no key is written.
            let sent = world.frames.len();
            world.hears(at(51), &message3_of(&ptk, 4, 2, 0x77), engine);
            assert_eq!(world.frames.len(), sent + 1);
            assert_eq!(engine.port.pairwise_installed(), pairwise);

            world.command(at(60), 2, StaCommand::Disconnect).unwrap();
            world.run_over(at(60), Some(engine));
            assert!(matches!(world.station.state, State::Idle));
            assert!(world.station.keys.clear());
            assert!(!engine.is_linked());
            assert_eq!(engine.port.pairwise_installed(), None);
            // The station's own frames, before the link, under it and after it, and the data take
            // their numbers from one space, as this BSS has no WMM: each once, and none is lost.
            assert_eq!(world.frames.last().unwrap()[..2], [0xc0, 0]);
            let numbers: Vec<_> = engine
                .port
                .published()
                .iter()
                .flat_map(|publication| &publication.frames)
                .map(|frame| u16::from_le_bytes([frame[22], frame[23]]) >> 4)
                .collect();
            assert!(numbers.iter().copied().eq(0..numbers.len() as u16));
            assert!(numbers.len() > world.frames.len());
            // Without a link the network's data ends there, unsent.
            let went = engine.went().len();
            engine.offer(at(61), 5);
            assert_eq!(engine.went().len(), went);
            assert_eq!(engine.net.home.last(), Some(&5));

            // It joins again: a link and a key of its own.
            engine.losses.0.clear();
            engine.at_handover = std::vec![6];
            world.join_over(100, engine, &wpa2_beacon(), &association_response(0));
            assert_eq!(engine.went().len(), went);
            world.hears(at(132), &message1(), engine);
            world.hears(at(133), &retry_message3(&ptk, 2, 0x99), engine);
            assert_eq!(engine.went()[went..], [(6, true, 1)]);
            assert!(engine.losses.0.is_empty());
        });
    });
}

/// On a BSS with QoS Messages 2 and 4 go over the held link, in the open and as Data without QoS, and
/// the data the network offered behind the release that Message 4 brings.
#[test]
fn a_handshake_goes_over_a_held_link_with_qos() {
    meeting(|engine| {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            engine.at_handover = std::vec![1];
            let wmm = wmm_element(1, 3, 10);
            let beacon = with_element(&wpa2_beacon(), &wmm);
            let response = with_element(&association_response(0), &wmm);
            world.join_over(0, engine, &beacon, &response);
            let before = engine.port.published().len();
            world.hears(at(32), &message1(), engine);
            let ptk = handshake_keys();
            world.hears(at(33), &retry_message3(&ptk, 2, 0x99), engine);
            assert!(world.station.is_connected());
            let went: Vec<_> = engine.port.published()[before..]
                .iter()
                .flat_map(|publication| &publication.frames)
                .map(|frame| (frame[0], frame[1] & 0x40 != 0))
                .collect();
            assert_eq!(went, [(0x08, false), (0x08, false), (0x88, true)]);
        });
    });
}

/// The access point renews the pairwise key: Messages 2 and 4 go under the old
/// key, the engine puts the new one in its place, and data goes on under it,
/// its packet numbers from the first, none of it lost.
#[test]
fn data_goes_on_under_a_renewed_pairwise_key() {
    use super::renewal::{message1 as renewing, message3 as renewed};
    meeting(|engine| {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            world.join_over(0, engine, &wpa2_beacon(), &association_response(0));
            world.hears(at(32), &message1(), engine);
            world.hears(at(33), &retry_message3(&handshake_keys(), 2, 0x99), engine);
            assert!(world.station.is_connected());
            engine.offer(at(40), 1);
            engine.offer(at(41), 2);
            assert_eq!(engine.went(), [(1, true, 1), (2, true, 2)]);
            let first = engine.port.pairwise_installed();

            world.hears(at(50), &renewing(3), engine);
            engine.offer(at(50), 3);
            assert_eq!(engine.port.pairwise_installed(), first);
            world.hears(at(51), &renewed(4, 2, 0x77), engine);
            assert_eq!(
                engine.eapol()[2..],
                [(true, 3), (true, 5)],
                "Messages 2 and 4 under the old key"
            );
            let second = engine.port.pairwise_installed();
            assert!(second.is_some());
            assert_ne!(second, first);

            engine.offer(at(60), 4);
            // Message 2 took the number before it, and Message 4 the one behind.
            assert_eq!(engine.went()[2..], [(3, true, 4), (4, true, 1)]);
            assert!(engine.losses.0.is_empty());
            engine.hear(at(61), &protected_received(from_access_point(9, 0x41), 1));
            assert_eq!(engine.net.received.len(), 1);

            world.command(at(70), 2, StaCommand::Disconnect).unwrap();
            world.run_over(at(70), Some(engine));
            assert!(world.station.keys.clear());
            assert_eq!(engine.port.pairwise_installed(), None);
        });
    });
}

/// An open network's data waits for nothing but the station's word, which
/// comes with the association: what the network offered in between goes.
#[test]
fn an_open_link_lets_go_what_was_offered_at_the_association() {
    meeting(|engine| {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            engine.at_handover = std::vec![1, 2];
            world.join_over(0, engine, &beacon(), &open_association_response());
            assert!(world.station.is_connected());
            assert_eq!(engine.went(), [(1, false, 0), (2, false, 0)]);
            assert_eq!(engine.net.home, [1, 2]);
            assert!(engine.losses.0.is_empty());
            engine.hear(at(40), &from_access_point(1, 0x41));
            assert_eq!(engine.net.received.len(), 1);
            world.command(at(60), 2, StaCommand::Disconnect).unwrap();
            world.run_over(at(60), Some(engine));
            assert!(matches!(world.station.state, State::Idle));
            assert!(!engine.is_linked());
        });
    });
}
