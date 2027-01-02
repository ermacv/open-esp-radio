//! The station and the data engine together, over the model port: every frame
//! the station hears comes through the engine, and every key and link it asks
//! for is the engine's, and so is every frame it sends.

use super::*;
use core::cell::RefCell;
use core::num::NonZeroU16;
use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, GateNow, PortPools, RadioPort, RxMetadata, StartPoll, TxPort,
};
use oer_protocols_ieee80211_contracts_lower_mac::{RetunePoll, Running};
use oer_protocols_ieee80211_core_datapath::engine::{
    EmptyLinkRoom, EngineData, EngineOfStation, FlowingData, FragmentContext, InterfacePolicy,
    Part, Peer as At, PeerPlace, ReceivePolicy, ReceiveRule as EngineRule, Rest, RxRefusals,
    StationCommanded, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::events::DataEvent;
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, CopiesFrames, First, Gives, GivesPlaces, Grant, GrantWay, More, OnItsOwnHart, Receives,
    Room, Sends, TakesGrant, TakesNone,
};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, DataLink};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelCaps,
    ModelLent, ModelPort, ModelRoom, StationModel,
};
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;
use oer_protocols_ieee80211_wire::data::MsduParts;
use std::collections::VecDeque;

type Port<'m> = ModelPort<'m, StationModel, MODEL_PLACES, Frame, TxList<1>>;
type StationEngine<'r, 'm> = EngineOfStation<
    'r,
    'm,
    Port<'m>,
    OneRate,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
>;

type StationPart<'r, 'm> = Part<
    'r,
    'm,
    Port<'m>,
    oer_protocols_ieee80211_contracts_lower_mac::Station,
    OneRate,
    1,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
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
    type Cell<'n>
        = TakesNone
    where
        Self: 'n;
    type Places<'n>
        = Copies<'n>
    where
        Self: 'n;

    fn room(&self, _: At<1>) -> Room {
        Room::Some
    }
    fn give(&mut self, peer: At<1>, _: First, most: NonZeroU16) -> Gives<TakesNone, Copies<'_>> {
        match self.places(peer, most) {
            GivesPlaces::Places(places) => Gives::Places(places),
            GivesPlaces::NoneYet => Gives::NoneYet,
        }
    }
    fn places(&mut self, _: At<1>, most: NonZeroU16) -> GivesPlaces<Copies<'_>> {
        GivesPlaces::Places(Copies(self, most.get().min(8)))
    }
}

/// Places of the network's, eight at the most.
struct Copies<'n>(&'n mut Net, u16);

impl CopiesFrames for Copies<'_> {
    fn count(&self) -> u16 {
        self.1
    }
    fn copy(&mut self, msdu: MsduParts<'_>) {
        self.0.received.push(msdu.payload.to_vec());
    }
}

impl Sends<ModelRoom, 1, MSDU> for Net {
    /// Its queue grows.
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, _peer: At<1>, _station: Eui48, _sleeps: Duration) {
        self.linked = true;
    }
    fn left(&mut self, _peer: At<1>) {
        self.linked = false;
        self.home.extend(self.waiting.drain(..));
    }
    fn raised(&mut self, into: &mut QueueSet<1>) {
        if core::mem::take(&mut self.raised) {
            into.insert(QueueId::of_tid(WmmUserPriority::UP0));
        }
    }
    type Way<'n>
        = &'n mut Self
    where
        Self: 'n;

    fn way(&mut self, _: At<1>) -> GrantWay<Self::Way<'_>> {
        GrantWay::Free(self)
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, 1, MSDU>> {
        self.answers.pop_front()
    }
}

impl TakesGrant<ModelRoom, 1, MSDU> for &mut Net {
    fn grant(self, mut grant: Grant<ModelRoom, 1, MSDU>) {
        let answer = match self.waiting.pop_front() {
            None => grant.unused(),
            Some(tag) => {
                let frame = &FRAMES[usize::from(tag)];
                grant.frame()[..frame.len()].copy_from_slice(frame);
                self.home.push(tag);
                let more = More::of(self.waiting.len() as u8);
                let payload = Length::new(frame.len() - ETHERNET).unwrap();
                grant.written(payload, more)
            }
        };
        self.answers.push_back(answer);
    }
}

/// What the engine told, for the station.
/// One ticket is enough for who reads a unit as it comes.
type Desk = UnitDesk<(), 1>;

fn desk() -> Desk {
    UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())
}

struct Controller {
    told: VecDeque<EngineTold>,
    desk: Desk,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            told: VecDeque::new(),
            desk: desk(),
        }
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
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<(), 1>, PEERS>) {
        let frame = unit.frame();
        self.told.push_back(EngineTold::Frame(
            frame.bytes.to_vec(),
            *frame.meta.common(),
        ));
        self.desk.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.desk.back(stranger.read());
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
        // How a chain ended is no loss, nor what became of one that was ready.
        if !matches!(
            event,
            DataEvent::AloneSettled { .. } | DataEvent::NextChain(_)
        ) {
            self.0.push(event);
        }
    }
}

/// The engine over the model port, as a composition holds them.
struct Meeting<'e, 'm> {
    engine: Occupied<'e, StationEngine<'e, 'm>>,
    port: Port<'m>,
    /// The proof of the run, but in a retune.
    running: Option<Running<'m>>,
    net: Net,
    told: Controller,
    losses: Losses,
    /// The MSDUs the network offers as the link is handed over: between the
    /// association and any key.
    at_handover: Vec<u8>,
    /// The world's blocks of the frames that the engine has in the port's.
    blocks: VecDeque<Block>,
    /// The station's place of its link's facts, while the engine has the word.
    room: Option<EmptyLinkRoom<Caps>>,
}

/// What a section is lent here.
type Section<'t, 'm> = Turn<'t, Port<'m>, (Net, Losses, Controller, LeastBackoff)>;

macro_rules! turn {
    ($meeting:expr, $now:expr) => {
        Section {
            port: &mut $meeting.port,
            network: &mut $meeting.net,
            events: &mut $meeting.losses,
            told: &mut $meeting.told,
            draws: &mut LeastBackoff,
            now: $now,
        }
    };
}

/// The flowing data of the engine.
fn flowing<'a, 'r, 'm>(
    engine: &'a mut StationEngine<'r, 'm>,
) -> FlowingData<'a, StationEngine<'r, 'm>, StationPart<'r, 'm>> {
    engine.interface().expect("the data flows")
}

impl<'m> Meeting<'_, 'm> {
    /// Whether each of the port's group key places holds a key.
    fn group_places(&self) -> [bool; 2] {
        let station = self
            .port
            .interface_state::<oer_protocols_ieee80211_contracts_lower_mac::Station>();
        station.groups.map(|key| key.is_some())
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
        flowing(&mut self.engine).refusals()
    }

    fn is_linked(&mut self) -> bool {
        matches!(
            flowing(&mut self.engine).access_point(),
            PeerPlace::Linked(_)
        )
    }
}

impl Meeting<'_, '_> {
    /// The engine does what is left to do behind a command and gives the ends that there are.
    fn settles(&mut self, now: Instant) {
        while self.engine.follows(&mut turn!(self, now)) == Rest::Round {
            let _ = self.engine.round(&mut turn!(self, now));
        }
        self.end_chains(now);
        let _ = self.engine.follows(&mut turn!(self, now));
        self.end_chains(now);
        while let Some(end) = self.engine.ended(&mut self.port) {
            let end = match end {
                StationEnd::Frame(ticket, end, block, rooms) => {
                    // The world's block is of no port.
                    self.port.block_unused(block);
                    let home = self.blocks.pop_front().expect("one frame at a time");
                    StationEnd::Frame(ticket, end, home, rooms)
                }
                StationEnd::Linked(ticket, done, _) => {
                    let room = self.room.take().expect("one word of the link at a time");
                    StationEnd::Linked(ticket, done, room)
                }
                StationEnd::Unlinked(ticket) => StationEnd::Unlinked(ticket),
                StationEnd::Released(ticket, done) => StationEnd::Released(ticket, done),
                StationEnd::Rested(ticket, done) => StationEnd::Rested(ticket, done),
                StationEnd::Is(ticket, end) => StationEnd::Is(ticket, end),
                StationEnd::Asked(..)
                | StationEnd::Agreed(_)
                | StationEnd::Watched(..)
                | StationEnd::Receives(..)
                | StationEnd::Stopped(_)
                | StationEnd::He(..)
                | StationEnd::Power(..)
                | StationEnd::Idle(..)
                | StationEnd::Quiet(..) => panic!("nobody asked for it"),
            };
            self.told.told.push_back(EngineTold::Ended(end));
        }
    }
}

impl DataEngine for Meeting<'_, '_> {
    fn command(&mut self, now: Instant, command: StationCommand<(), Block, Caps>) {
        let command = match command {
            StationCommand::Frame(ticket, mut given) => {
                // The frame goes in one of this port's blocks.
                let order = *given.order();
                let mpdu = given.mpdu().to_vec();
                let (home, before, then) = given.into_parts();
                self.blocks.push_back(home);
                let block = self.port.lend_block().expect("a buffer is free");
                let Ok(frame) = GivenFrame::encode(block, order, |octets| {
                    let frame = &mut octets[..mpdu.len()];
                    frame.copy_from_slice(&mpdu);
                    Some(frame)
                }) else {
                    panic!("it is as long");
                };
                StationCommand::Frame(ticket, frame.behind(before).then(then))
            }
            StationCommand::Link(ticket, room) => {
                let (facts, room) = room.vacate();
                self.room = Some(room);
                let LinkFacts::Made(link) = facts else {
                    panic!("the test's network announces no other set");
                };
                // The same link at the model's capabilities.
                let link = DataLink {
                    bss: BssData {
                        edca: SupportedEdca::new(link.bss.edca.get()).unwrap(),
                        protection: link.bss.protection,
                        widest: link.bss.widest,
                        color: link.bss.color,
                        own: link.bss.own,
                    },
                    peer: link.peer,
                    rates: link.rates,
                };
                let facts = Occupied::fill(leaked(), LinkFacts::Made(link));
                let _ = self
                    .engine
                    .command(StationCommand::Link(ticket, facts), &mut turn!(self, now));
                let went = self.went().len();
                for tag in core::mem::take(&mut self.at_handover) {
                    self.offer(now, tag);
                }
                assert_eq!(self.went().len(), went, "a link is held as it is made");
                return self.settles(now);
            }
            StationCommand::Unlink(ticket) => StationCommand::Unlink(ticket),
            StationCommand::Release(ticket, when) => StationCommand::Release(ticket, when),
            StationCommand::Rest(ticket) => StationCommand::Rest(ticket),
            StationCommand::Is(ticket, is, how) => StationCommand::Is(ticket, is, how),
            StationCommand::Ask(..)
            | StationCommand::Agreement(..)
            | StationCommand::Watch(..)
            | StationCommand::Receive(..)
            | StationCommand::He(..)
            | StationCommand::Power(..)
            | StationCommand::Quiet(..)
            | StationCommand::Idles(..)
            | StationCommand::Stop(_) => panic!("the test's network has none"),
        };
        let _ = self.engine.command(command, &mut turn!(self, now));
        self.settles(now);
    }

    // Its gate is the machine's of a move, which has its tests.
    fn stands(&mut self, on: Channel, now: Instant) {
        let running = self.running.take().expect("the radio runs");
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let retuning = self.port.retune(running, active(on).supported(), now);
        let Ok(RetunePoll::Running(running)) = self.port.poll_retune(retuning, &mut cx, now) else {
            panic!("the model tunes at once");
        };
        self.running = Some(running);
        self.settles(now);
    }

    fn receives(&mut self, rule: &StationReceive<Caps>, protection: InterfaceProtection) {
        // The same rule at the model's capabilities.
        let rule: StationReceive<ModelCaps> = match rule {
            StationReceive::OtherBssManagement => StationReceive::OtherBssManagement,
            StationReceive::Bss { network, filter } => StationReceive::Bss {
                network: *network,
                filter: SupportedFilter::new(filter.get()).expect("the model receives it"),
            },
        };
        match flowing(&mut self.engine).rule() {
            EngineRule::Off(off) => off.set(&rule, protection, &mut self.port),
            EngineRule::Set(mut set) => set.change(&rule, protection, &mut self.port),
        }
    }

    fn told(&mut self) -> Option<EngineTold> {
        self.told.told.pop_front()
    }
}

/// Run `body` over a running model installation, its gate open, its engine
/// flowing with no link.
fn meeting<R>(body: impl FnOnce(&mut Meeting<'_, '_>) -> R) -> R {
    let body = RefCell::new(Some(body));
    let future = core::pin::pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = Port::new(
                install.key,
                active::<ModelCaps>(channel(1).channel()).supported(),
            );
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let starting = port.start(
                install.stopped,
                active::<ModelCaps>(channel(1).channel()).supported(),
                Instant::EPOCH,
            );
            let Ok(StartPoll::Running(running)) =
                port.poll_start(starting, &mut cx, Instant::EPOCH)
            else {
                panic!("the model starts at once");
            };
            let policy = ReceivePolicy {
                late: Duration::from_millis(10),
                first: Duration::from_millis(60),
                gap: oer_portable_time_values::NonZeroDuration::constant::<100_000>(),
                reassembly: Duration::from_millis(500),
            };
            let mut slot = MaybeUninit::uninit();
            let mut fragments = [const { FragmentContext::new() }; 3];
            let mut engine = StationEngine::place(
                &mut slot,
                (
                    oer_protocols_ieee80211_core_datapath::engine::OneShare,
                    oer_protocols_ieee80211_core_datapath::engine::Lending {
                        section: 8,
                        left_free: 4,
                    },
                ),
                policy,
                (
                    oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
                    InterfacePolicy {
                        bss: BssData::unknown(),
                        rts: RtsThreshold::Off,
                        agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                        rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                    },
                ),
                install.data,
                install.gate,
                &mut fragments,
            );
            let EngineData::Rested(data) = engine.data() else {
                panic!("a new engine's data rests");
            };
            let _ = data.flows(&running);
            let mut meeting = Meeting {
                engine,
                port,
                running: None,
                net: Net::default(),
                told: Controller::default(),
                losses: Losses::default(),
                at_handover: Vec::new(),
                blocks: VecDeque::new(),
                room: None,
            };
            let ((), _) = flowing(&mut meeting.engine).gate(
                &mut turn!(meeting, Instant::EPOCH),
                |gate, port| {
                    let GateNow::Shut(shut) = gate else {
                        panic!("the gate is shut");
                    };
                    let _open = shut.open(port, &running);
                },
            );
            meeting.running = Some(running);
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
        let next = self.next();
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
    Pmk::from_bytes(PMK)
        .derive_ptk(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            oer_protocols_ieee80211_core_security_rsn::PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(LOCAL),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done()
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
            assert!(world.no_keys());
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

/// On a BSS with QoS Messages 2 and 4 go over the held link, in the open and as QoS Data, as
/// the data does that the network offered behind the release that Message 4 brings.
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
            assert_eq!(went, [(0x88, false), (0x88, false), (0x88, true)]);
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
            assert!(world.no_keys());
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
