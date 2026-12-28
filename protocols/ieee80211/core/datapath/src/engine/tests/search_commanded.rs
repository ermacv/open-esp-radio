//! Every order of a station's commands beside its data, its replies and the ends of its link and
//! its data. The link has a key and protected management frames, and QoS or none.
//!
//! - `C1`: a command that was taken ends once, and its end comes: at the latest as the data stops
//!   and the air is quiet;
//! - `C2`: every frame ends by its time and its peer's silence alone, whatever the gate and the
//!   link do; with both of them open what was asked for does too;
//! - `C3`: every buffer comes home;
//! - `C4`: no Sequence Number is given twice in its space, and the frames of a space go in its
//!   order; the packet numbers rise in each row that their receiver has one counter for: the
//!   management frames', a TID's, and all the data's of a peer without QoS;
//! - `C5`: a TID that an agreement was asked for is sent no data of the network's until its word
//!   comes, but where the request did not go;
//! - `C6`: the engine names no moment that has passed;
//! - `C7`: on a held link no frame of the engine's own goes, and the controller's do;
//! - `C8`: a stop ends by its frame's time and its peer's silence alone, a shut gate or a held link
//!   notwithstanding: last of all commands, with nothing of the station's in the port;
//! - `C10`: a watch says that a TID wants an agreement as soon as its data was laid, has none and may
//!   be asked for one, that one is idle at its time alone, and that it is over with the link;
//! - `C9`: from the word that it rests to its release or its link's end nothing of the station's goes.

use super::commanded::{give, link_without_qos, order, requests_until, tickets};
use super::receive::{protected_action, protecting_over_qos};
use super::search_both::{Reach, Visit, search};
use super::*;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, Idleness};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::Priorities;
use oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits;
use std::vec;

/// The world's first moment, before any frame's last.
const NOW: u64 = 1_000;
/// So late that no move of a search comes there: what ends then ends as the search lets all end.
const FAR: u64 = 10_000_000;
/// How long an agreement of a search may be idle.
const IDLE: NonZeroTimeUnits = NonZeroTimeUnits::constant::<50>();
const UP6: WmmUserPriority = WmmUserPriority::UP6;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    GivesManagement,
    GivesEapol,
    Asks,
    Watches,
    Agrees(Agreed),
    Offers,
    IsAsked,
    Ends(Air),
    Shuts,
    TimePasses,
    Unlinks,
    Holds,
    Rests,
    Releases,
    Stops,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    EapolBehindData,
    TwoWritersLieInOneList,
    AskedOverALaidFrame,
    EapolPassedTheAsked,
    NotSent,
    NotAcknowledged,
    GivenWentOnAHeldLink,
    OwnWentWithTheRelease,
    AllWentWithTheRelease,
    SaysItWants,
    SaysItIsIdle,
    SaysItIsOver,
}

/// What of the moves a search has.
#[derive(Clone, Copy)]
struct Shape {
    management: bool,
    eapol: bool,
    asks: bool,
    /// MSDUs that the network offers.
    offers: u32,
    is_asked: bool,
    shuts: bool,
    holds: bool,
    rests: bool,
    /// Its controller watches the TID, and an agreement may be idle.
    watches: bool,
    qos: PeerQos,
}

struct World<'w, 'id> {
    shape: Shape,
    engine: &'w mut StationEngine<'w, 'id, 8>,
    around: Around<'id, StationModel>,
    block: Option<ModelBlock>,
    management: bool,
    eapol: bool,
    ask: Asking,
    watch: Watching,
    /// Until when the agreement may be idle, when there is one.
    agreed: Option<Instant>,
    offered: u32,
    asked: bool,
    shut: bool,
    linked: bool,
    stopped: bool,
    /// The data was stopped.
    over: bool,
    link: Holding,
    /// The network's frames that lay in the port as the agreement was asked for.
    laid_before: Vec<u32>,
    /// The commands that were taken and have not ended.
    open: usize,
    /// The frames among them.
    frames: usize,
    free: usize,
    /// The time, which passes to a frame's last moment alone.
    clock: u64,
    read: usize,
    /// The last Sequence Number of the interface's space and of the data's, and the last packet
    /// number of the management frames and of the data.
    rows: [Option<u16>; 4],
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asking {
    Not,
    /// The TID rests, as soon as the request may go.
    Rests,
    /// The request did not go: the TID need not rest for its word.
    Unsent,
    Told,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Watching {
    Not,
    Out,
    Said,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Holding {
    NotYet,
    Held,
    /// The station is silent.
    Silent,
    Released,
}

impl World<'_, '_> {
    fn on_air(&self) -> bool {
        [VOICE, self.category()].iter().any(|category| {
            self.around.port.air(TxContender::Category(*category)) != HardwareIs::Free
        })
    }

    fn lies(&self, list: TxList<1>) -> usize {
        self.around.port.queue(list).laid.get()
    }

    /// The list of the data, and of EAPOL among it.
    fn eapols(&self) -> TxList<1> {
        QueueId::of_tid(match self.shape.qos {
            PeerQos::Qos => UP6,
            PeerQos::NonQos => WmmUserPriority::UP0,
        })
        .list()
    }

    /// The access category of that list.
    fn category(&self) -> WmmAccessCategory {
        match self.shape.qos {
            PeerQos::Qos => VOICE,
            PeerQos::NonQos => BEST_EFFORT,
        }
    }

    fn moves(&self) -> Vec<Move> {
        let Shape {
            management,
            eapol,
            asks,
            offers,
            is_asked,
            shuts,
            holds,
            rests,
            watches,
            qos: _,
        } = self.shape;
        let mut moves = Vec::new();
        if self.stopped {
            // Nothing begins behind it.
            if self.on_air() {
                moves.extend([Move::Ends(Air::Ack), Move::Ends(Air::NoAck)]);
            }
            if self.engine.deadline().is_some() && !self.on_air() {
                moves.push(Move::TimePasses);
            }
            return moves;
        }
        moves.push(Move::Stops);
        if management && self.block.is_some() && !self.management {
            moves.push(Move::GivesManagement);
        }
        if eapol && self.block.is_some() && !self.eapol {
            moves.push(Move::GivesEapol);
        }
        match self.ask {
            Asking::Not if asks => moves.push(Move::Asks),
            Asking::Rests | Asking::Unsent => moves.extend([
                Move::Agrees(Agreed::Window(
                    BlockAckWindow::constant::<8>(),
                    if watches {
                        Idleness::After(IDLE)
                    } else {
                        Idleness::Never
                    },
                )),
                Move::Agrees(Agreed::Nothing),
            ]),
            Asking::Not | Asking::Told => {}
        }
        if watches && self.watch != Watching::Out {
            moves.push(Move::Watches);
        }
        if self.offered < offers && self.linked {
            moves.push(Move::Offers);
        }
        if is_asked && !self.asked && self.linked {
            moves.push(Move::IsAsked);
        }
        if self.on_air() {
            moves.extend([Move::Ends(Air::Ack), Move::Ends(Air::NoAck)]);
        }
        if shuts && !self.shut && !self.on_air() {
            moves.push(Move::Shuts);
        }
        // A chain is not on the air for good: under one the time passes once.
        let deadline = self.engine.deadline();
        if deadline.is_some_and(|at| at.as_micros() < FAR) && (self.clock == NOW || !self.on_air())
        {
            moves.push(Move::TimePasses);
        }
        if self.linked {
            moves.push(Move::Unlinks);
            match self.link {
                Holding::NotYet if holds => moves.push(Move::Holds),
                Holding::NotYet if rests => moves.push(Move::Rests),
                Holding::Held | Holding::Silent => moves.push(Move::Releases),
                Holding::NotYet | Holding::Released => {}
            }
        }
        moves
    }

    fn gives(&mut self, class: FrameClass, tag: u8) {
        let block = self.block.take().expect("the block is here");
        let mut order = order(class, FrameProtection::Protected);
        // The later of the two goes first at times.
        order.until = Instant::from_micros(match class {
            FrameClass::Management => 200_000,
            _ => 100_000,
        });
        self.open += 1;
        self.frames += 1;
        let _ = give(self.engine, &mut self.around, block, order, tag);
    }

    fn commands(&mut self, command: StationCommand<(), ModelBlock, ModelCaps>) {
        self.open += 1;
        let _ = self.engine.command(command, &mut self.around.turn());
    }

    fn air_ends(&mut self, air: Air) {
        for category in [VOICE, self.category()] {
            self.around.port.set_air(category, air);
        }
        let _ = self.engine.transmitted(&mut self.around.turn());
        for category in [VOICE, self.category()] {
            self.around.port.set_air(category, Air::Hold);
        }
    }

    fn apply(&mut self, action: Move) {
        let voice = TxList::Own(
            VifRole::Station,
            crate::queues::OwnList::Home(TxContender::Category(VOICE)),
        );
        self.around.micros = self.clock;
        match action {
            Move::GivesManagement => {
                self.management = true;
                self.gives(FrameClass::Management, 1);
                if self.lies(voice) == 2 {
                    self.reached.push(Fact::TwoWritersLieInOneList);
                }
            }
            Move::GivesEapol => {
                self.eapol = true;
                let behind = self.lies(self.eapols()) != 0;
                self.gives(FrameClass::Eapol(UP6, self.shape.qos), 0xee);
                if behind && self.linked {
                    self.reached.push(Fact::EapolBehindData);
                }
                let went = self.around.port.published();
                let mut firsts = went.iter().map(|went| own(&went.frames[0]));
                let went = firsts.any(|own| matches!(own, Some((_, Own::Ask(..)))));
                if self.ask == Asking::Rests && self.linked && went {
                    self.reached.push(Fact::EapolPassedTheAsked);
                }
            }
            Move::Asks => {
                if self.lies(self.eapols()) != 0 {
                    self.reached.push(Fact::AskedOverALaidFrame);
                }
                self.ask = Asking::Rests;
                self.laid_before = laid(&self.around);
                // Its own time is a move where no EAPOL has one.
                let until = if self.shape.eapol { FAR } else { 100_000 };
                self.commands(requests_until(UP6, (until, 2)));
            }
            Move::Watches => {
                self.watch = Watching::Out;
                let of = Priorities::EMPTY.with(UP6);
                self.commands(StationCommand::Watch(tickets().watch, of));
            }
            Move::Agrees(agreed) => {
                self.ask = Asking::Told;
                // One that did not begin at the number that its request named is none.
                let named = self
                    .engine
                    .parts
                    .0
                    .number_of(PeerOf::ACCESS_POINT)
                    .is_some();
                self.agreed = match agreed {
                    Agreed::Window(..) if named => {
                        Some(Instant::from_micros(self.clock).saturating_add(IDLE.span()))
                    }
                    Agreed::Window(..) | Agreed::Nothing => None,
                };
                self.commands(StationCommand::Agreement(tickets().agreement, UP6, agreed));
            }
            Move::Offers => {
                self.offered += 1;
                self.around.net.offer(self.offered, UP6, DESTINATION);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::IsAsked => {
                self.asked = true;
                let request = &super::receive::addba(0)[24..];
                self.around
                    .port
                    .land(&protected_action(1, request), super::receive::verified());
                let _ = self.engine.received(&mut self.around.turn());
            }
            Move::Ends(air) => self.air_ends(air),
            Move::Shuts => {
                self.shut = true;
                let mut data = station_flowing(&mut *self.engine);
                let _ = close_gate!(data, self.around);
            }
            Move::TimePasses => self.time_passes(),
            Move::Holds => {
                self.link = Holding::Held;
                let around = &mut self.around;
                linked(&mut *self.engine, |peer| {
                    let _ = peer.hold(&mut around.turn());
                });
            }
            Move::Rests => {
                self.link = Holding::Silent;
                self.commands(StationCommand::Rest(tickets().rest));
            }
            Move::Releases if self.link == Holding::Silent => {
                self.link = Holding::Released;
                let waited = self.frames != 0 && self.ask == Asking::Rests;
                self.commands(StationCommand::Release(tickets().release, LetGo::FromRest));
                if waited && self.around.port.published().len() > self.read {
                    self.reached.push(Fact::AllWentWithTheRelease);
                }
            }
            Move::Releases => {
                self.link = Holding::Released;
                let around = &mut self.around;
                linked(&mut *self.engine, |peer| {
                    let _ = peer.release(&mut around.turn());
                });
                let went = &self.around.port.published()[self.read..];
                if went.iter().any(|went| went.frames[0][0] == 0xd0) {
                    self.reached.push(Fact::OwnWentWithTheRelease);
                }
            }
            Move::Stops => {
                self.stopped = true;
                self.linked = false;
                self.commands(StationCommand::Stop(tickets().stop));
            }
            Move::Unlinks => {
                self.linked = false;
                let mut data = station_flowing(&mut *self.engine);
                let PeerPlace::Linked(peer) = data.access_point() else {
                    panic!("the access point is linked");
                };
                let _ = peer.unlink(&mut self.around.turn());
            }
        }
        self.settles();
    }

    fn time_passes(&mut self) {
        let Some(at) = self.engine.deadline() else {
            return;
        };
        self.clock = self.clock.max(at.as_micros());
        self.around.micros = self.clock;
        let _ = self.engine.due(&mut self.around.turn());
        // As a pump asks behind each section, before it asks for the next moment.
        let _ = self.engine.follows(&mut self.around.turn());
        let now = Instant::from_micros(self.around.micros);
        if self.engine.deadline().is_some_and(|at| at <= now) {
            self.problems.push("C6 a moment that has passed is named");
        }
    }

    fn settles(&mut self) {
        while self
            .engine
            .round(&mut self.around.turn())
            .and(self.engine.follows(&mut self.around.turn()))
            == Rest::Round
        {}
        while let Some(end) = self.engine.ended(&mut self.around.port) {
            match self.open.checked_sub(1) {
                Some(left) => self.open = left,
                None => self.problems.push("C1 a command ends twice"),
            }
            if let StationEnd::Asked(_, FrameEnd::NotSent(_)) = &end
                && self.ask == Asking::Rests
            {
                self.ask = Asking::Unsent;
            }
            if let StationEnd::Watched(_, what) = &end {
                self.watched(*what);
            }
            if let StationEnd::Stopped(_) = &end {
                let mut data = station_flowing(&mut *self.engine);
                let gone = matches!(data.access_point(), PeerPlace::Free(_));
                let off = matches!(data.rule(), ReceiveRule::Off(_));
                let keyed = self.around.port.pairwise_installed().is_some();
                if self.open != 0 || self.on_air() || !gone || !off || keyed {
                    self.problems
                        .push("C8 a stop ends before the interface is empty");
                }
                let home = usize::from(self.block.is_some());
                if self.around.port.buffers_free().get() + home != self.free + 1 {
                    self.problems
                        .push("C8 the port has something of a stopped interface");
                }
            }
            if let StationEnd::Frame(_, end, block, _) = end {
                self.frames -= 1;
                self.block = Some(block);
                self.reached.extend(match end {
                    FrameEnd::Delivered => None,
                    FrameEnd::NotAcknowledged => Some(Fact::NotAcknowledged),
                    FrameEnd::NotSent(_) => Some(Fact::NotSent),
                });
            }
        }
        self.check();
    }

    /// The watch says `what`.
    fn watched(&mut self, what: Watched) {
        self.watch = Watching::Said;
        let now = Instant::from_micros(self.clock);
        let open = self.linked && matches!(self.link, Holding::NotYet | Holding::Released);
        let (fact, right) = match what {
            Watched::Wants(_) => (
                Fact::SaysItWants,
                open && self.agreed.is_none() && self.offered != 0,
            ),
            Watched::Idle(_) => (
                Fact::SaysItIsIdle,
                self.linked && self.agreed.is_some_and(|until| until <= now),
            ),
            Watched::Over => (Fact::SaysItIsOver, !self.linked || self.over),
        };
        self.reached.push(fact);
        if !right {
            self.problems.push("C10 a watch says what is not so");
        }
    }

    fn check(&mut self) {
        if self.watch == Watching::Out && !self.linked {
            self.problems.push("C10 a watch outlives its link");
        }
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("C4 a chain is not sealed by the key it names");
        }
        let chains: Vec<Vec<Vec<u8>>> = self.around.port.published()[self.read..]
            .iter()
            .map(|went| went.frames.clone())
            .collect();
        self.read = self.around.port.published().len();
        if self.link == Holding::Silent && self.linked && !chains.is_empty() {
            self.problems.push("C9 a silent station sends");
        }
        for chain in chains {
            if chain.len() > 1 && chain.iter().any(|mpdu| mpdu.ends_with(&[0xee; 3])) {
                self.problems.push("C4 EAPOL went in an aggregate");
            }
            for mpdu in chain {
                if self.link == Holding::Held && self.linked {
                    match mpdu[0] {
                        0xd0 => self
                            .problems
                            .push("C7 the engine's own went on a held link"),
                        0xc0 => self.reached.push(Fact::GivenWentOnAHeldLink),
                        _ => {}
                    }
                }
                // A retry repeats its number, and a control frame has none.
                if mpdu[1] & 0x08 != 0 || mpdu[0] & 0x0c == 0x04 {
                    continue;
                }
                if self.watch == Watching::Out
                    && self.linked
                    && self.agreed.is_none()
                    && matches!(self.link, Holding::NotYet | Holding::Released)
                    && named(&mpdu).is_some()
                {
                    self.problems.push("C10 data went and nobody said so");
                }
                let number = u16::from_le_bytes([mpdu[22], mpdu[23]]) >> 4;
                let data = mpdu[0] & 0x0c == 0x08;
                let header = if mpdu[0] == 0x88 { 26 } else { 24 };
                let mut rises = vec![(usize::from(data), number)];
                if mpdu[1] & 0x40 != 0 {
                    rises.push((2 + usize::from(data), u16::from(mpdu[header])));
                }
                if data
                    && self.ask == Asking::Rests
                    && self.linked
                    && named(&mpdu).is_some_and(|id| !self.laid_before.contains(&id))
                {
                    self.problems.push("C5 data of a TID that rests went");
                }
                for (row, number) in rises {
                    let last = self.rows[row].replace(number);
                    if last.is_some_and(|last| last >= number) {
                        self.problems.push("C4 a number is not above the last");
                    }
                }
            }
        }
    }

    /// The peer says nothing, and the time passes, as long as something is left to end so.
    fn lets_end(&mut self) {
        // An agreement is no frame's to wait for.
        for _ in 0..64 {
            if self.on_air() {
                self.air_ends(Air::NoAck);
            } else if self.engine.deadline().is_some() {
                self.time_passes();
            } else {
                break;
            }
            self.settles();
        }
    }

    /// Let everything end, the peer silent and the time passing: what is left is a problem.
    fn drain(&mut self) {
        self.lets_end();
        if self.frames != 0 {
            self.problems
                .push("C2 a frame outlives its time and its peer's silence");
        }
        if matches!(self.link, Holding::Held | Holding::Silent) && self.linked {
            // What rests with the link ends behind its release.
            self.apply(Move::Releases);
            self.lets_end();
        }
        let watches = usize::from(self.watch == Watching::Out);
        if (self.stopped || !self.shut) && self.open != watches {
            self.problems
                .push("C2 a command outlives its time and its peer's silence");
        }
        let _ = stop_data!(self.engine, &mut self.around.turn());
        self.over = true;
        self.settles();
        if self.on_air() {
            self.air_ends(Air::NoAck);
            self.settles();
        }
        if self.open != 0 || self.block.is_none() {
            self.problems
                .push("C1 a command does not end with the data");
        }
        if self.around.port.buffers_free().get() != self.free {
            self.problems.push("C3 a buffer did not come home");
        }
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{}|{}|{}",
            (
                (
                    self.management,
                    self.eapol,
                    self.ask,
                    self.watch,
                    self.agreed
                ),
                (self.offered, self.asked, self.shut, self.linked, self.link),
                (self.open, self.block.is_some(), self.clock),
            ),
            self.laid_before,
            self.around.net.key(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(shape: Shape, path: &[Move]) -> Visit<Move, Fact> {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let (engine, mut around) = match shape.qos {
            PeerQos::Qos => protecting_over_qos(run, &mut slot),
            PeerQos::NonQos => {
                let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
                link_without_qos(engine, &mut around);
                let _ = install_key(&mut *engine, &mut around, 1);
                (engine, around)
            }
        };
        around.micros = NOW;
        let block = around.port.lend_block().unwrap();
        let free = around.port.buffers_free().get();
        let mut world = World {
            shape,
            engine,
            around,
            block: Some(block),
            management: false,
            eapol: false,
            ask: Asking::Not,
            watch: Watching::Not,
            agreed: None,
            offered: 0,
            asked: false,
            shut: false,
            linked: true,
            stopped: false,
            over: false,
            link: Holding::NotYet,
            laid_before: Vec::new(),
            open: 0,
            frames: 0,
            free,
            clock: NOW,
            read: 0,
            rows: [None; 4],
            reached: Vec::new(),
            problems: Vec::new(),
        };
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        let (moves, key) = (world.moves(), world.key());
        world.drain();
        Visit {
            moves,
            key,
            problems: core::mem::take(&mut world.problems),
            reached: core::mem::take(&mut world.reached),
        }
    })
}

/// Two frames of the controller's, one behind the data of its TID, over a shut gate too.
/// The short run has it whole.
#[test]
fn search_every_order_of_a_stations_frames() {
    let shape = Shape {
        management: true,
        eapol: true,
        asks: false,
        offers: 2,
        is_asked: false,
        shuts: true,
        holds: false,
        rests: false,
        watches: false,
        qos: PeerQos::Qos,
    };
    let must = [Fact::EapolBehindData, Fact::NotSent, Fact::NotAcknowledged];
    let replay = |path: &[Move]| replay(shape, path);
    search("a station's frames", 20_000, &must, Reach::Whole, replay);
}

/// EAPOL and data of a TID whose agreement is asked for.
fn an_agreement_beside_eapol_as_far_as(reach: Reach) {
    let shape = Shape {
        management: false,
        eapol: true,
        asks: true,
        offers: 2,
        is_asked: false,
        shuts: false,
        holds: false,
        rests: false,
        watches: false,
        qos: PeerQos::Qos,
    };
    let must = [
        Fact::EapolBehindData,
        Fact::AskedOverALaidFrame,
        Fact::EapolPassedTheAsked,
    ];
    let replay = |path: &[Move]| replay(shape, path);
    search("an agreement beside EAPOL", 20_000, &must, reach, replay);
}

/// The short run has every order of the first 7 moves.
#[test]
fn search_every_order_of_an_agreement_beside_eapol() {
    an_agreement_beside_eapol_as_far_as(Reach::Moves(7));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_an_agreement_beside_eapol_whole() {
    an_agreement_beside_eapol_as_far_as(Reach::Whole);
}

/// A TID that is watched, before its agreement, in it and behind it.
fn a_watch_as_far_as(reach: Reach) {
    let shape = Shape {
        management: false,
        eapol: false,
        asks: true,
        offers: 2,
        is_asked: false,
        shuts: false,
        holds: true,
        rests: false,
        watches: true,
        qos: PeerQos::Qos,
    };
    let must = [Fact::SaysItWants, Fact::SaysItIsIdle, Fact::SaysItIsOver];
    let replay = |path: &[Move]| replay(shape, path);
    search("a watch", 20_000, &must, reach, replay);
}

/// The short run has every order of the first 6 moves.
#[test]
fn search_every_order_of_a_watch() {
    a_watch_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_a_watch_whole() {
    a_watch_as_far_as(Reach::Whole);
}

/// The two writers of an interface's own list, each with a management frame, over a shut gate and a held
/// link too.
fn the_two_writers_as_far_as(reach: Reach) {
    let shape = Shape {
        management: true,
        eapol: false,
        asks: true,
        offers: 0,
        is_asked: true,
        shuts: true,
        holds: true,
        rests: false,
        watches: false,
        qos: PeerQos::Qos,
    };
    let must = [
        Fact::TwoWritersLieInOneList,
        Fact::NotSent,
        Fact::NotAcknowledged,
        Fact::GivenWentOnAHeldLink,
        Fact::OwnWentWithTheRelease,
    ];
    let replay = |path: &[Move]| replay(shape, path);
    search("the two writers", 20_000, &must, reach, replay);
}

/// The short run has every order of the first 6 moves.
#[test]
fn search_every_order_of_the_two_writers() {
    the_two_writers_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_the_two_writers_whole() {
    the_two_writers_as_far_as(Reach::Whole);
}

/// EAPOL among data that a hold or a shut gate keeps, to a peer with QoS and to one without.
/// The short run has it whole.
#[test]
fn search_every_order_of_eapol_that_waits() {
    for qos in [PeerQos::Qos, PeerQos::NonQos] {
        let shape = Shape {
            management: false,
            eapol: true,
            asks: false,
            offers: 2,
            is_asked: false,
            shuts: true,
            holds: true,
            rests: false,
            watches: false,
            qos,
        };
        let must = [Fact::EapolBehindData, Fact::NotSent, Fact::NotAcknowledged];
        let replay = |path: &[Move]| replay(shape, path);
        search("EAPOL that waits", 20_000, &must, Reach::Whole, replay);
    }
}

/// A station that is told to rest, before and behind the word: the two writers of its own list, and the
/// network's data beside a frame of its controller's.
fn a_silence_as_far_as(reach: Reach) {
    let writers = Shape {
        management: true,
        eapol: false,
        asks: true,
        offers: 0,
        is_asked: true,
        shuts: false,
        holds: false,
        rests: true,
        watches: false,
        qos: PeerQos::Qos,
    };
    let data = Shape {
        management: false,
        eapol: true,
        asks: false,
        offers: 2,
        is_asked: false,
        ..writers
    };
    let ends = [Fact::NotSent, Fact::NotAcknowledged];
    for (shape, must) in [
        (writers, &[Fact::AllWentWithTheRelease][..]),
        (data, &[Fact::EapolBehindData]),
    ] {
        let must = [&ends[..], must].concat();
        search("a silence", 20_000, &must, reach, |path| {
            replay(shape, path)
        });
    }
}

/// The short run has every order of the first 6 moves.
#[test]
fn search_every_order_of_a_silence() {
    a_silence_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_a_silence_whole() {
    a_silence_as_far_as(Reach::Whole);
}
