//! Every order of a station's commands beside its data, its replies and the ends of its link and
//! its data. The link has QoS, a key, and protected management frames.
//!
//! - `C1`: a command that was taken ends once, and its end comes: at the latest as the data stops
//!   and the air is quiet;
//! - `C2`: with the gate open every frame ends by its time and its peer's silence alone;
//! - `C3`: every buffer comes home;
//! - `C4`: no Sequence Number is given twice in its space, and the frames of a space go in its
//!   order; the packet numbers of the management frames rise;
//! - `C5`: a TID that an agreement was asked for is sent no data of the network's until its word
//!   comes;
//! - `C6`: the engine names no moment that has passed;
//! - `C7`: on a held link no frame of the engine's own goes, and the controller's do.

use super::commanded::{ask, give, order};
use super::receive::{protected_action, protecting_over_qos};
use super::search_both::{Visit, search};
use super::*;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use std::vec;

/// The world's first moment, before any frame's last.
const NOW: u64 = 1_000;
const UP6: WmmUserPriority = WmmUserPriority::UP6;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    GivesManagement,
    GivesEapol,
    Asks,
    Agrees(Agreed),
    Offers,
    IsAsked,
    Ends(Air),
    Shuts,
    TimePasses,
    Unlinks,
    Holds,
    Releases,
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
}

struct World<'w, 'id> {
    shape: Shape,
    engine: &'w mut StationEngine<'id, 8>,
    around: Around<'id, StationModel>,
    block: Option<ModelBlock>,
    management: bool,
    eapol: bool,
    ask: Asking,
    offered: u32,
    asked: bool,
    shut: bool,
    linked: bool,
    link: Holding,
    /// The network's frames that lay in the port as the agreement was asked for.
    laid_before: Vec<u32>,
    /// The commands that were taken and have not ended.
    open: usize,
    free: usize,
    /// The time, which passes to a frame's last moment alone.
    clock: u64,
    read: usize,
    /// The last Sequence Number and packet number of each row: the interface's, TID 6's, the
    /// management frames' packet numbers.
    rows: [Option<u16>; 3],
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asking {
    Not,
    /// The TID rests.
    Rests,
    Told,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Holding {
    NotYet,
    Held,
    Released,
}

impl World<'_, '_> {
    fn on_air(&self) -> bool {
        self.around.port.air(VOICE) != HardwareIs::Free
    }

    fn lies(&self, list: TxList<1>) -> usize {
        self.around.port.queue(list).laid.get()
    }

    fn eapols(&self) -> TxList<1> {
        QueueId::of_tid(UP6).list()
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
        } = self.shape;
        let mut moves = Vec::new();
        if management && self.block.is_some() && !self.management {
            moves.push(Move::GivesManagement);
        }
        if eapol && self.block.is_some() && !self.eapol {
            moves.push(Move::GivesEapol);
        }
        match self.ask {
            Asking::Not if asks => moves.push(Move::Asks),
            Asking::Rests => moves.extend([
                Move::Agrees(Agreed::Window(8)),
                Move::Agrees(Agreed::Nothing),
            ]),
            Asking::Not | Asking::Told => {}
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
        if self.engine.deadline().is_some() && (self.clock == NOW || !self.on_air()) {
            moves.push(Move::TimePasses);
        }
        if self.linked {
            moves.push(Move::Unlinks);
            match self.link {
                Holding::NotYet if holds => moves.push(Move::Holds),
                Holding::Held => moves.push(Move::Releases),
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
        let _ = give(self.engine, &mut self.around, block, order, tag);
    }

    fn commands(&mut self, command: StationCommand<ModelBlock>) {
        self.open += 1;
        let _ = self.engine.command((), command, &mut self.around.turn());
    }

    fn air_ends(&mut self, air: Air) {
        self.around.port.set_air(VOICE, air);
        let _ = self.engine.transmitted(&mut self.around.turn());
        self.around.port.set_air(VOICE, Air::Hold);
    }

    fn apply(&mut self, action: Move) {
        let voice = TxList::Own(VifRole::Station, VOICE);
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
                self.gives(FrameClass::Eapol(UP6, PeerQos::Qos), 0xee);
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
                self.commands(StationCommand::Ask(ask(UP6)));
            }
            Move::Agrees(agreed) => {
                self.ask = Asking::Told;
                self.commands(StationCommand::Agreement(UP6, agreed));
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
        let now = Instant::from_micros(self.around.micros);
        if self.engine.deadline().is_some_and(|at| at <= now) {
            self.problems.push("C6 a moment that has passed is named");
        }
    }

    fn settles(&mut self) {
        while self.engine.round(&mut self.around.turn()) == Rest::Round {}
        while let Some(((), end)) = self.engine.ended(&mut self.around.port) {
            match self.open.checked_sub(1) {
                Some(left) => self.open = left,
                None => self.problems.push("C1 a command ends twice"),
            }
            match end {
                StationEnd::Frame(end, block) => {
                    self.block = Some(block);
                    self.reached.extend(match end {
                        FrameEnd::Delivered => None,
                        FrameEnd::NotAcknowledged => Some(Fact::NotAcknowledged),
                        FrameEnd::NotSent(_) => Some(Fact::NotSent),
                    });
                }
                StationEnd::Asked(_) | StationEnd::Agreed => {}
            }
        }
        self.check();
    }

    fn check(&mut self) {
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("C4 a chain is not sealed by the key it names");
        }
        let chains: Vec<Vec<Vec<u8>>> = self.around.port.published()[self.read..]
            .iter()
            .map(|went| went.frames.clone())
            .collect();
        self.read = self.around.port.published().len();
        for chain in chains {
            if chain.len() > 1 && chain.iter().any(|mpdu| mpdu[26..29] == [0xee; 3]) {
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
                let number = u16::from_le_bytes([mpdu[22], mpdu[23]]) >> 4;
                let data = mpdu[0] & 0x0c == 0x08;
                let mut rises = vec![(usize::from(data), number)];
                if !data {
                    rises.push((2, u16::from(mpdu[24])));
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

    /// Let everything end, the peer silent and the time passing: what is left is a problem.
    fn drain(&mut self) {
        if self.link == Holding::Held && self.linked {
            // What rests with the link ends behind its release.
            self.apply(Move::Releases);
        }
        if !self.shut {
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
            if self.open != 0 {
                self.problems
                    .push("C2 a frame outlives its time and its peer's silence");
            }
        }
        let _ = station_flowing(&mut *self.engine).stop(&mut self.around.turn());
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
                (self.management, self.eapol, self.ask),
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
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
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
            offered: 0,
            asked: false,
            shut: false,
            linked: true,
            link: Holding::NotYet,
            laid_before: Vec::new(),
            open: 0,
            free,
            clock: NOW,
            read: 0,
            rows: [None; 3],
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
    };
    let must = [Fact::EapolBehindData, Fact::NotSent, Fact::NotAcknowledged];
    let replay = |path: &[Move]| replay(shape, path);
    search("a station's frames", 20_000, &must, replay);
}

/// EAPOL and data of a TID whose agreement is asked for.
#[test]
fn search_every_order_of_an_agreement_beside_eapol() {
    let shape = Shape {
        management: false,
        eapol: true,
        asks: true,
        offers: 2,
        is_asked: false,
        shuts: false,
        holds: false,
    };
    let must = [
        Fact::EapolBehindData,
        Fact::AskedOverALaidFrame,
        Fact::EapolPassedTheAsked,
    ];
    let replay = |path: &[Move]| replay(shape, path);
    search("an agreement beside EAPOL", 20_000, &must, replay);
}

/// The two writers of an interface's own list, each with a management frame, over a shut gate and a held
/// link too.
#[test]
fn search_every_order_of_the_two_writers() {
    let shape = Shape {
        management: true,
        eapol: false,
        asks: true,
        offers: 0,
        is_asked: true,
        shuts: true,
        holds: true,
    };
    let must = [
        Fact::TwoWritersLieInOneList,
        Fact::NotSent,
        Fact::NotAcknowledged,
        Fact::GivenWentOnAHeldLink,
        Fact::OwnWentWithTheRelease,
    ];
    let replay = |path: &[Move]| replay(shape, path);
    search("the two writers", 20_000, &must, replay);
}
