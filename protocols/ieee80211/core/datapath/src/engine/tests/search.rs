//! Every order of a station engine's sections over the model port, as
//! `design/engine-model.py` searches its model, at its bounds: two TIDs of
//! one access category, a window of two, three subframes an aggregate, three
//! buffers out at once, a budget of two, two attempts a frame; three MSDUs
//! offered, one loss, four requests. The network answers a grant in the turn that made it,
//! or at any later step.
//!
//! The engine holds its places, which are not copied, so a state is not
//! kept: each is reached again by replaying its path from a fresh
//! installation. A data's stop is the installation's halt: the data stops
//! at once, the radio stops, the places rest and the radio starts again.
//! States are merged by their whole key: the world's, the engine's private
//! fields (read in this crate's tests) and the model port's state. Only the
//! book's admission instants are left out: no lifetime (an hour) expires
//! within a path. Every step from a state is checked, also one into a state
//! seen before; a seen state is not explored again. The properties are read
//! through the engine's public API and the model port's.
//!
//! The port's book holds what was laid: an MSDU ends at the network when
//! its frame is written, so the book's frames are read by the MSDU names their
//! payloads carry.

use super::search_both::Reach;
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::ChainLength;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceSpace;
use oer_protocols_ieee80211_testing_model::StationModel;
use oer_protocols_ieee80211_testing_model::Went;
use std::string::String;

const TIDS: [WmmUserPriority; 2] = [WmmUserPriority::UP0, WmmUserPriority::UP3];
const WINDOW: u16 = 2;
/// The most frames of a publication under it: no more than the window.
const PUBLICATION: u16 = WINDOW;
const LENT: usize = 3;
const BUDGET: u8 = 2;
const ATTEMPTS: u8 = 2;
/// The longest path: every step spends a bound, ends a chain or answers
/// a round owed, so a longer one is a section that keeps owing work.
const DEPTH: usize = 40;

/// What the search may still do.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub offers: u32,
    pub losses: u8,
    pub requests: u8,
    /// When the network answers a grant.
    pub pace: Pace,
}

/// The answer the air gives the chain on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answer {
    /// Every frame that went is acknowledged.
    Ack,
    /// None is.
    NoAck,
    /// The first only.
    First,
    /// All but the first.
    AllButFirst,
}

/// A request of the controller or of the installation machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ask {
    Link,
    Hold,
    Release,
    Unlink,
    Agree(usize),
    EndAgreement(usize),
    Sequence(usize),
    Named,
    CloseGate,
    OpenGate,
    Flows,
    StopData,
    /// A key is installed in the link's empty place.
    InstallKey,
    /// The link's installed key is removed (a leave).
    RemoveKey,
}

/// What a search must have reached, by its configuration: properties that hold of the
/// worlds visited say nothing of those the world never offered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// An aggregate went under an agreement.
    AnAggregateWent,
    /// A BlockAckReq moved the recipient's window.
    AskedToMove,
    /// An agreement's window was full, and an MSDU waited for it at the network.
    TheWindowWasFull,
    /// An MSDU numbered past its TID's window lies, and waits for the window.
    LayPastTheWindow,
    /// Of an aggregate some frames were acknowledged, and one that was not stayed.
    PartOfAnAggregateStayed,
    /// A frame that missed went again.
    WentAgain,
    /// A key's write waited for the chain on the air, and was told at its end.
    WroteAtAChainsEnd,
    /// The gate's closing waited for the chain on the air, and was told at its end.
    ShutAtAChainsEnd,
    /// A named TID's number was told at the end of its last frame.
    NamedAtAChainsEnd,
    /// A named TID's number was told as its last buffer came back unused.
    NamedAtAnUnusedBuffer,
    /// What waited through a hold went with its release.
    WentWithTheRelease,
    /// So did a BlockAckReq.
    AskedWithTheRelease,
    /// A link ended while its chain was on the air.
    UnlinkedUnderItsChain,
    /// The data stopped while a chain was on the air.
    StoppedUnderAChain,
    /// A section owed a round.
    OwedARound,
    /// The network wrote a frame for a link that ended, or for data that stopped.
    WrittenForNobody,
    /// The network wrote a frame for a link that was held meanwhile.
    WrittenForAHeldLink,
    /// The network wrote a frame for a TID that was named meanwhile.
    WrittenForANamedTid,
    /// The network wrote a frame while its link's key was being written.
    WrittenWhileTheKeyWas,
}

/// The named TID's place as its view shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Naming {
    Unnamed,
    Draining(usize),
    Named(usize),
}

/// The search's index of `tid`.
fn tid_index(tid: WmmUserPriority) -> usize {
    TIDS.iter()
        .position(|known| *known == tid)
        .unwrap_or(TIDS.len())
}

/// One step of the search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    /// The network offers an MSDU of a TID.
    Offer(usize),
    /// The chain on the air ends.
    Ended(Answer),
    /// A request.
    Asked(Ask),
    /// The pump's turn: a round owed.
    Turn,
    /// The network answers the oldest grant it holds.
    Answers,
    /// The oldest grant is of a TID that was named meanwhile, and the MSDU it was for ended at
    /// the network: its buffer comes back unused.
    Declines,
}

/// The stop's last answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stop {
    NotAsked,
    Stopped,
}

/// The world before a step.
struct Before {
    published: usize,
    keying: Awaited,
    /// The MSDUs whose frames the book holds.
    laid: Vec<u32>,
    /// The MSDUs the book keeps for a retry, the air quiet.
    kept: Vec<u32>,
    /// The MSDU of a single MPDU on the air.
    single: Option<u32>,
    /// The named TID.
    hold: Option<usize>,
    /// Whether its number was told.
    told: bool,
    closing: Awaited,
    on_air: bool,
    held: bool,
    linked: bool,
    /// The MSDUs that waited at the network.
    offered: Vec<u32>,
    /// The frames told as left behind so far.
    left_behind: usize,
}

/// Whether the world asked for a write or the gate's closing and was not
/// yet told its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Awaited {
    No,
    Yes,
}

/// The link's key as the world was last told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyTold {
    Empty,
    Installed,
}

/// The engine and everything around it.
struct World<'w, 'id> {
    engine: &'w mut StationEngine<'w, 'id, LENT>,
    around: Around<'id, StationModel>,
    /// The radio runs: a data's stop stops it and starts it again.
    right: oer_protocols_ieee80211_contracts_lower_mac::StopRight<'id>,
    left: Bounds,
    offered: u32,
    /// What the last move owed.
    owed: Rest,
    stop: Stop,
    /// A close asked, no `gate_closed` yet.
    /// A BlockAckReq went in this step.
    asked_to_move: bool,
    /// It did on a link that was held until this step.
    asked_by_a_release: bool,
    /// The chain on the air is a BlockAckReq.
    asking: bool,
    closing: Awaited,
    /// A key change or removal asked, no `key_ended` yet.
    keying: Awaited,
    key: KeyTold,
    /// The keys' ends read so far.
    keys_told: usize,
    /// The link generation: one more at each link.
    generation: u32,
    /// The generation each offered MSDU was offered in, by its id.
    born: Vec<u32>,
    /// The times each MSDU's frame went on the air, by its id.
    aired: Vec<u8>,
    /// Each MSDU's MPDU as it was laid, by its id: what the book held of
    /// it once its memory came home.
    written: Vec<Option<Vec<u8>>>,
    agreed: [bool; 2],
    hold: Option<usize>,
    /// Whether the named TID's number was told.
    told: bool,
    /// Each offered MSDU's TID.
    tids: Vec<usize>,
    /// The link generation each publication went in.
    /// The publications the order's check read.
    checked: usize,
    /// Where this link began: the publications and the homecomings before
    /// it are another link's.
    link_from: (usize, usize),
    /// Each TID's next first transmission's number, this link.
    next: [Option<u16>; 2],
    /// The numbers told for named TIDs, by TID, this generation.
    named: Vec<(usize, u16)>,
    /// A told number no first transmission of its TID carried yet.
    carried: [Option<u16>; 2],
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl<'w, 'id> World<'w, 'id> {
    fn new(
        run: Running<'id, StationModel>,
        slot: &'w mut Ground<RoomOf<StationEngine<'w, 'id, LENT>>>,
        bounds: Bounds,
    ) -> Self {
        let Running {
            port,
            data: rights,
            gate,
            live,
            right,
        } = run;
        let (room, contexts) = slot.parts();
        Self {
            engine: held(StationEngine::place(
                room,
                (
                    OneShare,
                    Lending {
                        section: BUDGET,
                        left_free: 4,
                    },
                ),
                POLICY,
                (station_address(), interface(BssData::unknown())),
                rights,
                gate,
                contexts,
            )),
            around: Around::new(
                port,
                live,
                Net {
                    pace: bounds.pace,
                    ..Net::new()
                },
            ),
            right,
            left: bounds,
            offered: 0,
            owed: Rest::Event,
            stop: Stop::NotAsked,
            agreed: [false; 2],
            hold: None,
            told: false,
            tids: Vec::new(),
            checked: 0,
            link_from: (0, 0),
            closing: Awaited::No,
            asked_to_move: false,
            asked_by_a_release: false,
            asking: false,
            keying: Awaited::No,
            key: KeyTold::Empty,
            keys_told: 0,
            generation: 0,
            born: Vec::new(),
            aired: Vec::new(),
            written: Vec::new(),
            next: [None; 2],
            named: Vec::new(),
            carried: [None; 2],
            reached: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn flowing(&mut self) -> bool {
        matches!(self.engine.data(), EngineData::Flowing(_))
    }

    fn linked(&mut self) -> bool {
        match self.engine.interface() {
            Some(mut flowing) => {
                matches!(flowing.access_point(), PeerPlace::Linked(_))
            }
            None => false,
        }
    }

    fn held(&mut self) -> bool {
        match self.engine.interface() {
            Some(mut flowing) => match flowing.access_point() {
                PeerPlace::Linked(mut linked) => linked.is_held(),
                PeerPlace::Free(_) => false,
            },
            None => false,
        }
    }

    /// The named TID's place, by the view: none named, its number not told,
    /// or told.
    fn naming(&mut self) -> Option<Naming> {
        match self.engine.interface() {
            Some(mut flowing) => match flowing.access_point() {
                PeerPlace::Linked(mut linked) => Some(match linked.naming() {
                    NamePlace::Unnamed(_) => Naming::Unnamed,
                    NamePlace::Draining(draining) => Naming::Draining(tid_index(draining.tid())),
                    NamePlace::Named(named) => Naming::Named(tid_index(named.tid())),
                }),
                PeerPlace::Free(_) => None,
            },
            None => None,
        }
    }

    fn gate_open(&mut self) -> bool {
        self.flowing() && self.engine.gate.is() == GateIs::Open
    }

    /// Whether the gate is shut.
    fn gate_shut(&self) -> bool {
        self.engine.gate.is() == GateIs::Shut
    }

    /// What the key's place offers: an installation, a removal, or nothing.
    fn key_ask(&mut self) -> Option<Ask> {
        match self.engine.interface() {
            Some(mut flowing) => match flowing.access_point() {
                PeerPlace::Linked(mut linked) => match linked.key() {
                    KeyPlace::Empty(_) => Some(Ask::InstallKey),
                    KeyPlace::Installed(_) => Some(Ask::RemoveKey),
                    KeyPlace::Writing(_) => None,
                },
                PeerPlace::Free(_) => None,
            },
            None => None,
        }
    }

    fn on_air(&self) -> bool {
        self.around.port.state().on_air
    }

    /// What may happen next.
    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.left.offers > 0 {
            moves.extend((0..TIDS.len()).map(Move::Offer));
        }
        if !self.around.net.held.is_empty() {
            moves.push(Move::Answers);
            // One TID is named, so a grant that goes its way is of it alone.
            if let Some(Naming::Draining(tid)) = self.naming()
                && self.around.net.held[0].priorities().has(TIDS[tid])
            {
                moves.push(Move::Declines);
            }
        }
        if self.on_air() {
            moves.push(Move::Ended(Answer::Ack));
            if self.left.losses > 0 {
                moves.push(Move::Ended(Answer::NoAck));
                let last = self.around.port.published().last();
                let aggregate =
                    !self.asking && last.is_some_and(|went| went.single == Went::Aggregate);
                if aggregate {
                    moves.push(Move::Ended(Answer::First));
                    moves.push(Move::Ended(Answer::AllButFirst));
                }
            }
        }
        if self.left.requests > 0 {
            moves.extend(self.requests().into_iter().map(Move::Asked));
        }
        if self.owed == Rest::Round {
            moves.push(Move::Turn);
        }
        moves
    }

    fn requests(&mut self) -> Vec<Ask> {
        let mut asks = Vec::new();
        let flowing = self.flowing();
        if flowing && !self.linked() {
            asks.push(Ask::Link);
        }
        let linked = self.linked();
        let held = self.held();
        let naming = self.naming();
        if linked && !held {
            asks.extend([Ask::Hold, Ask::Unlink]);
            for (tid, agreed) in self.agreed.iter().enumerate() {
                // An agreement begins where the view offers it: on the TID
                // whose named number was told.
                if *agreed {
                    asks.push(Ask::EndAgreement(tid));
                } else if naming == Some(Naming::Named(tid)) {
                    asks.push(Ask::Agree(tid));
                } else {
                    // No agreement stands on the TID, and the view offers none.
                }
                if naming == Some(Naming::Unnamed) {
                    asks.push(Ask::Sequence(tid));
                }
            }
        }
        if linked && held {
            asks.extend([Ask::Release, Ask::Unlink]);
        }
        if linked {
            asks.extend(self.key_ask());
        }
        if matches!(naming, Some(Naming::Draining(_) | Naming::Named(_))) {
            asks.push(Ask::Named);
        }
        if flowing && self.gate_open() {
            asks.push(Ask::CloseGate);
        }
        if flowing && self.gate_shut() {
            asks.push(Ask::OpenGate);
        }
        if !flowing {
            asks.push(Ask::Flows);
        }
        if flowing {
            asks.push(Ask::StopData);
        }
        asks
    }

    /// Apply `step`; its problems are kept.
    fn apply(&mut self, step: Move) {
        let before = self.before();
        let rest = match step {
            Move::Offer(tid) => {
                self.left.offers -= 1;
                self.offered += 1;
                self.tids.push(tid);
                self.born.push(self.generation);
                self.aired.push(0);
                self.written.push(None);
                self.around.net.offer(self.offered, TIDS[tid], DESTINATION);
                Some(self.engine.offered(&mut self.around.turn()))
            }
            Move::Ended(answer) => {
                if answer != Answer::Ack {
                    self.left.losses -= 1;
                }
                let port = &mut self.around.port;
                match answer {
                    Answer::Ack => port.set_air(BEST_EFFORT, Air::Ack),
                    Answer::NoAck => port.set_air(BEST_EFFORT, Air::NoAck),
                    Answer::First => {
                        port.set_air(BEST_EFFORT, Air::Ack);
                        port.acknowledge(FrameSet::prefix(ChainLength::constant::<1>()));
                    }
                    Answer::AllButFirst => {
                        port.set_air(BEST_EFFORT, Air::Ack);
                        port.acknowledge(FrameSet::from_bits(u64::MAX << 1));
                    }
                }
                let rest = self.engine.transmitted(&mut self.around.turn());
                // The chain that went in this step has its end in a step of its own.
                self.around.port.set_air(BEST_EFFORT, Air::Hold);
                Some(rest)
            }
            Move::Asked(ask) => {
                self.left.requests -= 1;
                self.ask(ask)
            }
            Move::Turn => Some(self.engine.round(&mut self.around.turn())),
            Move::Answers => {
                self.around.net.answer_oldest();
                Some(self.engine.offered(&mut self.around.turn()))
            }
            Move::Declines => {
                self.around.net.decline_oldest();
                Some(self.engine.offered(&mut self.around.turn()))
            }
        };
        self.owed = rest.unwrap_or(Rest::Event);
        self.read_the_gate();
        for end in &key_ends(&self.around)[self.keys_told..] {
            self.keying = Awaited::No;
            self.key = match end {
                KeyWritten::Installed => KeyTold::Installed,
                KeyWritten::Removed => KeyTold::Empty,
            };
        }
        self.keys_told = key_ends(&self.around).len();
        // A key that waited and does not come is written by nobody.
        if self.engine.parts.0.keys.place(Index::residue(0)).is() != KeyIs::Writing {
            self.keying = Awaited::No;
        }
        let named = self.engine.parts.0.number_of(PeerOf::ACCESS_POINT);
        if let Some((tid, number)) = named.filter(|_| !self.told) {
            let tid = tid_index(tid);
            if self.hold != Some(tid) {
                self.problems
                    .push("a number was told for a TID nobody named");
            }
            self.told = true;
            self.named.push((tid, number.get()));
            if let Some(carried) = self.carried.get_mut(tid) {
                *carried = Some(number.get());
            }
        }
        for id in laid(&self.around) {
            if let Some(written @ None) = self.written.get_mut(id as usize - 1) {
                *written = mpdu_of(&self.around, id);
            }
        }
        self.check_own(&before);
        self.reach(&before, step);
        self.check_step(&before, step);
        self.check(rest);
    }

    /// A closing that was asked is over once the gate is shut.
    fn read_the_gate(&mut self) {
        if self.gate_shut() {
            self.closing = Awaited::No;
        }
    }

    /// What the engine wrote itself in this step is taken out: a BlockAckReq of an agreement that
    /// stands, to a number behind which no frame of the TID lies, and never on a link that is held.
    /// And none is owed that a call is still to be made for.
    fn check_own(&mut self, before: &Before) {
        let own = named_own(&take_own(&mut self.around));
        if !own.is_empty() {
            self.asking = true;
            if self.held() {
                self.problems
                    .push("what the engine wrote itself went on a held link");
            }
            self.asked_by_a_release = before.held;
        } else if !self.on_air() || self.around.port.published().len() != before.published {
            self.asking = false;
        } else {
            // The chain on the air is the one that was.
        }
        for (_, frame) in own {
            let Own::Request(tid, start) = frame else {
                self.problems.push("a reply went to nobody's request");
                continue;
            };
            let Some(tid) = TIDS.iter().position(|of| of.value() == tid) else {
                self.problems
                    .push("a BlockAckReq of a TID nobody offered went");
                continue;
            };
            if !self.agreed[tid] {
                self.problems
                    .push("a BlockAckReq went without an agreement");
            }
            self.asked_to_move = true;
            let start = SequenceNumber::new(start).unwrap();
            let skips = laid(&self.around)
                .into_iter()
                .filter(|id| self.tids[*id as usize - 1] == tid)
                .filter_map(|id| mpdu_of(&self.around, id))
                .any(|mpdu| {
                    let control =
                        oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
                            mpdu[22], mpdu[23],
                        ]);
                    SequenceNumber::from_sequence_control(control).precedes(start)
                });
            if skips {
                self.problems
                    .push("a BlockAckReq passes a frame that is to go yet");
            }
        }
        let part = &self.engine.parts.0;
        let owed = part.plane.bar_owed(PeerOf::ACCESS_POINT).is_some();
        let lies =
            TxList::own(VifRole::Station).any(|list| self.around.port.queue(list).laid.get() != 0);
        if owed && !lies && self.engine.parts.goes(crate::engine::ACCESS_POINT) == Goes::All {
            self.problems
                .push("a BlockAckReq is owed, and nobody writes it");
        }
    }

    /// What this step reached.
    fn reach(&mut self, before: &Before, step: Move) {
        let ended = matches!(step, Move::Ended(_));
        let chains = &self.around.port.published()[before.published..];
        let ids = |frames: &[Vec<u8>]| -> Vec<u32> {
            frames.iter().filter_map(|mpdu| named(mpdu)).collect()
        };
        let went: Vec<u32> = chains.iter().flat_map(|went| ids(&went.frames)).collect();
        let aggregate = chains.iter().any(|went| went.single == Went::Aggregate);
        let partly = matches!(step, Move::Ended(Answer::First | Answer::AllButFirst));
        let laid = laid(&self.around);
        let stayed = before.laid.iter().filter(|id| laid.contains(id));
        let stayed = stayed.filter(|id| self.aired_of(**id) > 0).count() > 0;
        let of = |tid: usize, ids: &[u32]| {
            ids.iter()
                .filter(|id| self.tids[**id as usize - 1] == tid)
                .count()
        };
        let waiting = self.around.net.offered();
        let full = (0..TIDS.len()).any(|tid| {
            self.agreed[tid] && of(tid, &waiting) > 0 && of(tid, &laid) == usize::from(WINDOW)
        });
        let answered = step == Move::Answers;
        let wrote = laid.iter().any(|id| before.offered.contains(id));
        let facts = [
            (Fact::AnAggregateWent, aggregate),
            (Fact::AskedToMove, core::mem::take(&mut self.asked_to_move)),
            (
                Fact::AskedWithTheRelease,
                core::mem::take(&mut self.asked_by_a_release),
            ),
            (Fact::TheWindowWasFull, full),
            (Fact::PartOfAnAggregateStayed, partly && stayed),
            (
                Fact::WentAgain,
                went.iter().any(|id| self.aired_of(*id) > 0),
            ),
            (
                Fact::WroteAtAChainsEnd,
                ended && before.keying == Awaited::Yes && self.keying == Awaited::No,
            ),
            (
                Fact::ShutAtAChainsEnd,
                ended && before.closing == Awaited::Yes && self.closing == Awaited::No,
            ),
            (Fact::NamedAtAChainsEnd, ended && !before.told && self.told),
            (
                Fact::NamedAtAnUnusedBuffer,
                step == Move::Declines && !before.told && self.told,
            ),
            (
                Fact::WentWithTheRelease,
                step == Move::Asked(Ask::Release) && !went.is_empty(),
            ),
            (
                Fact::UnlinkedUnderItsChain,
                step == Move::Asked(Ask::Unlink) && before.on_air,
            ),
            (
                Fact::StoppedUnderAChain,
                step == Move::Asked(Ask::StopData) && before.on_air,
            ),
            (Fact::OwedARound, self.owed == Rest::Round),
            (
                Fact::WrittenForNobody,
                answered && self.left_behind() > before.left_behind,
            ),
            (
                Fact::WrittenForAHeldLink,
                answered && wrote && before.linked && before.held,
            ),
            (
                Fact::WrittenForANamedTid,
                answered && wrote && before.hold.is_some() && !before.told,
            ),
            (
                Fact::WrittenWhileTheKeyWas,
                answered && wrote && before.keying == Awaited::Yes,
            ),
        ];
        let reached = facts.into_iter().filter(|(_, is)| *is);
        self.reached.extend(reached.map(|(fact, _)| fact));
    }

    /// The frames told as left behind so far.
    fn left_behind(&self) -> usize {
        let seen = self.around.seen.0.iter();
        seen.filter(|event| matches!(event, Event::Lost(DataLoss::LeftBehind)))
            .count()
    }

    /// What a step is checked against: the world before it.
    fn before(&mut self) -> Before {
        let (held, linked) = (self.held(), self.linked());
        let laid = laid(&self.around);
        let quiet = !self.on_air();
        let kept = laid
            .iter()
            .copied()
            .filter(|id| quiet && self.aired_of(*id) > 0)
            .collect();
        let single = match self.around.port.published().last() {
            Some(went) if !quiet && !self.asking && went.single == Went::Single => {
                went.frames.first().and_then(|mpdu| named(mpdu))
            }
            _ => None,
        };
        Before {
            published: self.around.port.published().len(),
            keying: self.keying,
            laid,
            kept,
            single,
            hold: self.hold,
            told: self.told,
            closing: self.closing,
            on_air: self.on_air(),
            held,
            linked,
            offered: self.around.net.offered(),
            left_behind: self.left_behind(),
        }
    }

    fn aired_of(&self, id: u32) -> u8 {
        self.aired.get(id as usize - 1).copied().unwrap_or(0)
    }

    /// The model's checks of a publication and of the book, from what the
    /// world sees: the publications, the book's MSDUs and their MPDUs.
    fn check_step(&mut self, before: &Before, action: Move) {
        let published: Vec<Vec<Vec<u8>>> = self.around.port.published()[before.published..]
            .iter()
            .map(|went| went.frames.clone())
            .collect();
        let after = laid(&self.around);
        // A named TID's intake waits until its agreement begins or its name
        // is released. What was being written for it as it was named is laid, and its
        // number is told after that.
        let unholds = matches!(action, Move::Asked(Ask::Agree(_) | Ask::Named))
            || (action == Move::Answers && !before.told);
        if let Some(tid) = before.hold
            && !unholds
            && after.iter().any(|id| {
                !before.laid.contains(id) && self.tids.get(*id as usize - 1) == Some(&tid)
            })
        {
            self.problems
                .push("an MSDU of a named TID was written before its hold ended");
        }
        for (index, frames) in published.iter().enumerate() {
            if before.keying == Awaited::Yes && self.keying == Awaited::Yes {
                self.problems
                    .push("a chain went while a key change awaited");
            }
            // The MSDUs of the publication, by the names their payloads
            // carry.
            let ids: Vec<u32> = frames.iter().filter_map(|mpdu| named(mpdu)).collect();
            if ids.len() != frames.len() {
                self.problems
                    .push("a publication's frame carries no offered MSDU");
            }
            if index == 0
                && !before.kept.is_empty()
                && !ids.iter().any(|id| before.kept.contains(id))
            {
                self.problems
                    .push("a frame went before the frames kept for their retry");
            }
            for (front, id) in frames.iter().zip(&ids) {
                if self.born.get(*id as usize - 1) != Some(&self.generation) {
                    self.problems.push("an ended link's frame went");
                }
                let up = front[24] & 0x07;
                let Some(tid) = TIDS.iter().position(|tid| tid.value() == up) else {
                    continue;
                };
                if self.agreed[tid] {
                    let sequence = |front: &[u8]| {
                        SequenceNumber::from_sequence_control(
                            oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
                                front[22], front[23],
                            ]),
                        )
                        .get()
                    };
                    let oldest = after
                        .iter()
                        .filter(|held| self.born.get(**held as usize - 1) == Some(&self.generation))
                        .filter_map(|held| mpdu_of(&self.around, *held))
                        .filter(|held| held[24] & 0x07 == up)
                        .map(|held| sequence(&held))
                        .min();
                    if oldest.is_some_and(|oldest| sequence(front) - oldest >= WINDOW) {
                        self.problems.push("a frame went beyond its window");
                    }
                }
            }
            for id in ids {
                if let Some(count) = self.aired.get_mut(id as usize - 1) {
                    *count += 1;
                }
            }
        }
        // What was being written as the change was asked is laid under the key that is
        // still installed.
        if before.keying == Awaited::Yes
            && self.keying == Awaited::Yes
            && action != Move::Answers
            && after.iter().any(|id| !before.laid.contains(id))
        {
            self.problems
                .push("an MSDU was written while a key change awaited");
        }
        if let (Move::Ended(Answer::NoAck), Some(single)) = (action, before.single)
            && after.contains(&single)
        {
            self.problems
                .push("a frame that went as one MPDU and missed was kept");
        }
        if !self.on_air() && after.iter().any(|id| self.aired_of(*id) >= ATTEMPTS) {
            self.problems.push("a frame is kept with no attempt left");
        }
        self.check_window(&after);
        self.check_blocked(&after);
    }

    /// What lies past its TID's window is the next publication at the most. The window begins at the oldest number
    /// the book holds of the TID, and bounds what is transmitted (IEEE Std 802.11-2024, 10.25.6.7), which is held
    /// where a chain goes; what lies is gathered while a chain as long as the window is out.
    fn check_window(&mut self, laid: &[u32]) {
        for (tid, up) in TIDS.iter().enumerate() {
            if !self.agreed[tid] {
                continue;
            }
            let numbers: Vec<u16> = laid
                .iter()
                .filter(|id| self.born.get(**id as usize - 1) == Some(&self.generation))
                .filter_map(|id| mpdu_of(&self.around, *id))
                .filter(|front| front[24] & 0x07 == up.value())
                .map(|front| {
                    SequenceNumber::from_sequence_control(
                        oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
                            front[22], front[23],
                        ]),
                    )
                    .get()
                })
                .collect();
            if let (Some(oldest), Some(newest)) = (numbers.iter().min(), numbers.iter().max())
                && newest - oldest >= WINDOW
            {
                self.reached.push(Fact::LayPastTheWindow);
                if newest - oldest >= WINDOW + PUBLICATION {
                    self.problems.push(
                        "an MSDU numbered past its TID's window and one publication is in the book",
                    );
                }
            }
        }
    }

    /// A TID held by its window moves when its frames in the book
    /// settle: with none there, the air quiet and nothing awaited, its
    /// queued MSDUs go.
    fn check_blocked(&mut self, laid: &[u32]) {
        if self.owed == Rest::Round
            || self.on_air()
            || !self.around.net.held.is_empty()
            || self.awaits_an_end()
            || self.hold.is_some()
            || !self.linked()
            || self.held()
            || !self.gate_open()
        {
            return;
        }
        let waiting: Vec<u32> = self.around.net.offered();
        for tid in 0..TIDS.len() {
            let mut ids = (1..=self.offered).filter(|id| self.tids[*id as usize - 1] == tid);
            let waits = ids.clone().any(|id| waiting.contains(&id));
            if waits && !ids.any(|id| laid.contains(&id)) && laid.is_empty() {
                self.problems
                    .push("an MSDU waits, and nobody has a step that moves it");
            }
        }
    }

    fn ask(&mut self, ask: Ask) -> Option<Rest> {
        if ask == Ask::StopData {
            self.agreed = [false; 2];
            self.hold = None;
            self.stop_data();
            return None;
        }
        let refused = "a request the engine's state admits was refused";
        if matches!(ask, Ask::CloseGate | Ask::OpenGate) {
            let Some(mut flowing) = self.engine.interface() else {
                self.problems.push(refused);
                return None;
            };
            return Some(if ask == Ask::CloseGate {
                self.closing = Awaited::Yes;
                close_gate!(flowing, self.around)
            } else {
                open_gate!(flowing, self.around)
            });
        }
        let mut turn = self.around.turn();
        match ask {
            Ask::Flows => {
                let EngineData::Rested(data) = self.engine.data() else {
                    self.problems.push(refused);
                    return None;
                };
                self.stop = Stop::NotAsked;
                let _ = data.flows(self.around.live());
                None
            }
            Ask::Link => {
                let Some(mut flowing) = self.engine.interface() else {
                    self.problems.push(refused);
                    return None;
                };
                // A controller gives the interface its rule before the link.
                if let ReceiveRule::Off(off) = flowing.rule() {
                    let rule = super::rules::station();
                    off.set(&rule, InterfaceProtection::Open, turn.port);
                }
                let PeerPlace::Free(free) = flowing.access_point() else {
                    self.problems.push(refused);
                    return None;
                };
                let owed = free.link(station_link(ATTEMPTS, HOUR), Carrying::Carrying, &mut turn);
                self.next = [None; 2];
                self.agreed = [false; 2];
                self.hold = None;
                self.named.clear();
                self.carried = [None; 2];
                self.link_from = (
                    self.around.port.published().len(),
                    self.around.net.home().len(),
                );
                self.generation += 1;
                Some(owed)
            }
            ask => {
                let Some(mut flowing) = self.engine.interface() else {
                    self.problems.push(refused);
                    return None;
                };
                let PeerPlace::Linked(mut linked) = flowing.access_point() else {
                    self.problems.push(refused);
                    return None;
                };
                match ask {
                    Ask::Hold => Some(linked.hold(&mut turn)),
                    Ask::Release => Some(linked.release(&mut turn)),
                    Ask::Unlink => {
                        self.agreed = [false; 2];
                        self.hold = None;
                        Some(linked.unlink(&mut turn))
                    }
                    Ask::Agree(tid) => match linked.naming() {
                        NamePlace::Named(named) if named.tid() == TIDS[tid] => {
                            self.agreed[tid] = true;
                            self.hold = None;
                            Some(named.tx_agreement(granted(WINDOW), &mut turn))
                        }
                        _ => {
                            self.problems.push(refused);
                            None
                        }
                    },
                    Ask::EndAgreement(tid) => {
                        self.agreed[tid] = false;
                        Some(linked.tx_agreement_ended(TIDS[tid], &mut turn))
                    }
                    Ask::Sequence(tid) => match linked.naming() {
                        NamePlace::Unnamed(unnamed) => {
                            self.hold = Some(tid);
                            self.told = false;
                            match unnamed.name(TIDS[tid], &mut turn) {
                                Ok(rest) => Some(rest),
                                Err(NoSpace) => {
                                    self.problems.push(refused);
                                    None
                                }
                            }
                        }
                        _ => {
                            self.problems.push(refused);
                            None
                        }
                    },
                    Ask::Named => {
                        self.hold = None;
                        match linked.naming() {
                            NamePlace::Draining(draining) => Some(draining.release(&mut turn)),
                            NamePlace::Named(named) => Some(named.release(&mut turn)),
                            NamePlace::Unnamed(_) => {
                                self.problems.push(refused);
                                None
                            }
                        }
                    }
                    Ask::InstallKey => match linked.key() {
                        KeyPlace::Empty(empty) => {
                            self.keying = Awaited::Yes;
                            Some(empty.install(new_key(1), &mut turn).0)
                        }
                        KeyPlace::Installed(_) | KeyPlace::Writing(_) => {
                            self.problems.push(refused);
                            None
                        }
                    },
                    Ask::RemoveKey => match linked.key() {
                        KeyPlace::Installed(installed) => {
                            self.keying = Awaited::Yes;
                            Some(installed.remove(&mut turn))
                        }
                        KeyPlace::Empty(_) | KeyPlace::Writing(_) => {
                            self.problems.push(refused);
                            None
                        }
                    },
                    _ => None,
                }
            }
        }
    }

    /// Whether the world awaits an end it asked for: a key's write that
    /// waits, or the gate's closing.
    fn awaits_an_end(&self) -> bool {
        self.keying == Awaited::Yes || self.closing == Awaited::Yes
    }

    /// The installation's halt: the data's stop, at once, then the
    /// radio's stop with the places' rest, and its start again.
    fn stop_data(&mut self) {
        let keys = key_ends(&self.around).len();
        let lost = self.lost();
        // The frames of the chain at the stop, on the air or ended and not settled.
        let chained = self.around.port.air(TxContender::Category(BEST_EFFORT)) != HardwareIs::Free;
        let aired = match self.around.port.published().last() {
            Some(went) if chained && !self.asking => went.frames.len(),
            _ => 0,
        };
        let EngineData::Flowing(flowing) = self.engine.data() else {
            self.problems.push("a stop of stopped data was asked");
            return;
        };
        let _ = flowing.stop(&mut self.around.turn());
        // A closing whose air is quiet ends here, as at any turn of the radio.
        self.read_the_gate();
        if !matches!(self.engine.data(), EngineData::Stopped(_)) {
            self.problems.push("the data's stop did not answer at once");
        }
        // The stop is the end of the run's keys: it tells none, and a
        // write that waited is not written.
        if key_ends(&self.around).len() != keys {
            self.problems.push("a stop told a key's end");
        }
        self.keying = Awaited::No;
        self.key = KeyTold::Empty;
        let Some(running) = self.around.live.take() else {
            self.problems
                .push("the radio did not run at the data's stop");
            return;
        };
        let engine = &mut *self.engine;
        let seen = &mut self.around.seen;
        let live = crate::model::cycle(
            &mut self.around.port,
            running,
            &mut self.right,
            |port, stopped| {
                if let EngineData::Stopped(data) = engine.data() {
                    data.rest(stopped, port, seen);
                }
            },
        );
        self.around.live = Some(live);
        // The port's record begins anew.
        self.keys_told = key_ends(&self.around).len();
        self.closing = Awaited::No;
        self.stop = Stop::Stopped;
        // Each frame of the chain the stop ended was reported lost once,
        // its fate unknown, and nothing else was.
        if self.lost().saturating_sub(lost) != aired {
            self.problems
                .push("a frame the chains held at the stop was not reported unknown once");
        }
    }

    /// The frames reported lost on the air, their fate unknown, so far.
    fn lost(&self) -> usize {
        self.around
            .seen
            .0
            .iter()
            .filter(|event| matches!(event, Event::Lost(DataLoss::Indeterminate)))
            .count()
    }

    /// The MSDUs in each place.
    fn places(&mut self) -> (Vec<u32>, Vec<u32>) {
        (laid(&self.around), self.around.net.offered())
    }

    fn check(&mut self, rest: Option<Rest>) {
        let (laid, waiting) = self.places();
        let home = &self.around.net.home();
        // Every offered MSDU waits at the network or ended there, once,
        // and what the book holds ended there as it was written.
        let mut sorted = home.clone();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() != home.len() {
            self.problems.push("an MSDU came home twice");
        }
        if laid.iter().any(|id| !home.contains(id)) {
            self.problems.push("an MSDU is in the book and not home");
        }
        if home.len() + waiting.len() != self.offered as usize {
            self.problems.push("an MSDU is in two places or in none");
        }
        // A stop from every state.
        if self.stop == Stop::Stopped && !self.flowing() {
            if !waiting.is_empty() || !laid.is_empty() {
                self.problems.push("the data stopped with frames left");
            }
            if !self.gate_shut() {
                self.problems
                    .push("the data stopped with the gate not shut");
            }
            if self.linked() {
                self.problems.push("the data stopped with a link left");
            }
        }
        if !self.linked() && !waiting.is_empty() {
            self.problems.push("a link ended with its MSDUs waiting");
        }
        // Every buffer is free, laid or out with a grant.
        let out = self.around.port.rooms_out().get();
        if out != self.around.net.held.len() {
            self.problems.push("a buffer is out and no grant holds it");
        }
        // The link is open, so a key here is one that seals nothing: no chain says that
        // it is sealed. What a sealed link's key promises is `search_seals`'.
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("an open link's chain is sealed, or a key is written under it");
        }
        // Order a TID: each link's first transmissions of a TID carry
        // consecutive numbers, a number a sequence request took aside.
        self.check_order();
        // Nothing waits for a call nobody makes.
        if rest == Some(Rest::Event) && self.flowing() {
            let before = (
                self.around.net.home().len(),
                self.around.port.published().len(),
                self.places(),
                self.engine.key(),
            );
            let again = self.engine.round(&mut self.around.turn());
            let after = (
                self.around.net.home().len(),
                self.around.port.published().len(),
                self.places(),
                self.engine.key(),
            );
            if before != after || again == Rest::Round {
                self.problems.push("work waits for a call nobody makes");
            }
        }
    }

    fn check_order(&mut self) {
        let published = self.around.port.published().to_vec();
        for went in published.iter().skip(self.checked) {
            for front in &went.frames {
                let retried = front[1] & 0x08 != 0;
                if retried {
                    continue;
                }
                let control =
                    oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
                        front[22], front[23],
                    ]);
                let sequence = SequenceNumber::from_sequence_control(control).get();
                let up = front[24] & 0x07;
                let Some(tid) = TIDS.iter().position(|tid| tid.value() == up) else {
                    self.problems.push("a frame of a TID nobody offered went");
                    continue;
                };
                let mut expected = self.next[tid].unwrap_or(0);
                while self.withdrawn_below_a_named_number(tid, expected) {
                    expected += 1;
                }
                if sequence != expected {
                    self.problems
                        .push("a TID's first transmissions are out of order or have a gap");
                }
                if let Some(told) = self.carried[tid].take()
                    && sequence != told
                {
                    self.problems
                        .push("the first transmission after a named number does not carry it");
                }
                self.next[tid] = Some(sequence + 1);
            }
        }
        self.checked = published.len();
    }

    /// Whether `sequence` of `tid` is a number this link drew for an MSDU
    /// withdrawn from the book before any transmission, below a number told
    /// for a named TID: it named nothing to anyone, and the peer counts from
    /// the named one.
    fn withdrawn_below_a_named_number(&self, tid: usize, sequence: u16) -> bool {
        let named_above = self
            .named
            .iter()
            .any(|&(named, number)| named == tid && sequence < number);
        if !named_above {
            return false;
        }
        let (published_from, _) = self.link_from;
        let numbered = |front: &[u8]| {
            let control = oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
                front[22], front[23],
            ]);
            (
                front[24] & 0x07,
                SequenceNumber::from_sequence_control(control).get(),
            )
        };
        let wanted = (TIDS[tid].value(), sequence);
        let transmitted = self.around.port.published()[published_from..]
            .iter()
            .flat_map(|went| &went.frames)
            .any(|front| numbered(front) == wanted);
        let laid = laid(&self.around);
        let withdrawn = (1..=self.offered)
            .filter(|id| self.born.get(*id as usize - 1) == Some(&self.generation))
            .filter(|id| !laid.contains(id))
            .filter_map(|id| self.written.get(id as usize - 1).cloned().flatten())
            .any(|front| numbered(&front) == wanted);
        withdrawn && !transmitted
    }

    /// The whole state: the world's, the engine's private fields and the
    /// model port's. Equal keys behave alike.
    fn key(&mut self) -> String {
        let mut home = self.around.net.home().clone();
        home.sort_unstable();
        let waiting = self.around.net.key();
        std::format!(
            "{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}",
            (self.left.offers, self.left.losses, self.left.requests),
            self.offered,
            self.owed,
            self.stop,
            self.agreed,
            self.hold,
            self.tids,
            waiting,
            home,
            self.next,
            (&self.named, self.carried),
            self.link_from,
            (self.closing, self.keying, self.key, self.told),
            (self.generation, &self.born, &self.aired),
            self.engine.key(),
            self.around.port.state_key(),
        )
    }
}

/// What a replayed path found at its last step.
struct Visit {
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
    moves: Vec<Move>,
    key: String,
}

fn replay(path: &[Move], bounds: Bounds) -> Visit {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::new();
        let mut world = World::new(run, &mut slot, bounds);
        for (index, step) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*step);
        }
        Visit {
            reached: core::mem::take(&mut world.reached),
            problems: core::mem::take(&mut world.problems),
            moves: world.moves(),
            key: world.key(),
        }
    })
}

/// What a search found: its size and each problem with a path to it.
pub(super) struct Found {
    /// Distinct states.
    pub nodes: usize,
    /// Steps taken: each a section from a state, checked.
    pub ways: usize,
    pub depth: usize,
    reached: Vec<Fact>,
    pub problems: Vec<(&'static str, String)>,
}

/// Every order behind the steps `from`, as far as `reach`.
fn search(from: &[Move], bounds: Bounds, reach: Reach, ceiling: usize) -> Found {
    let mut found = Found {
        nodes: 0,
        ways: 0,
        depth: 0,
        reached: Vec::new(),
        problems: Vec::new(),
    };
    let mut seen = super::search_both::Seen::default();
    let mut ahead = std::collections::VecDeque::from([from.to_vec()]);
    while let Some(path) = ahead.pop_front() {
        let visit = replay(&path, bounds);
        found.ways += 1;
        found.depth = found.depth.max(path.len());
        for fact in visit.reached {
            if !found.reached.contains(&fact) {
                found.reached.push(fact);
            }
        }
        for problem in visit.problems {
            if !found.problems.iter().any(|(seen, _)| *seen == problem) {
                found.problems.push((problem, std::format!("{path:?}")));
            }
        }
        // A state reached before is not explored again; the step into it
        // was checked above.
        if !seen.insert(&visit.key) {
            continue;
        }
        found.nodes += 1;
        // A ceiling against an explosion, not a pinned figure.
        if found.nodes > ceiling {
            found.problems.push((
                "the search passed its ceiling of nodes",
                std::format!("{} nodes over a ceiling of {ceiling}", found.nodes),
            ));
            break;
        }
        if !reach.goes_on(path.len() - from.len()) {
            continue;
        }
        if path.len() >= DEPTH {
            if !visit.moves.is_empty()
                && !found
                    .problems
                    .iter()
                    .any(|(seen, _)| *seen == "a path ran past its bound")
            {
                found
                    .problems
                    .push(("a path ran past its bound", std::format!("{path:?}")));
            }
            continue;
        }
        for action in visit.moves {
            let mut child = path.clone();
            child.push(action);
            ahead.push_back(child);
        }
    }
    found
}

/// The most nodes a search at the ordinary bounds visits and one at named bounds:
/// ceilings against an explosion, several
/// times what they take, never a pinned figure.
const ORDINARY_CEILING: usize = 200_000;
const NAMED_CEILING: usize = 3_000_000;

/// What each search beside a network that answers at once must reach.
const EVERY: [Fact; 13] = [
    Fact::AskedToMove,
    Fact::AnAggregateWent,
    Fact::TheWindowWasFull,
    Fact::LayPastTheWindow,
    Fact::PartOfAnAggregateStayed,
    Fact::WentAgain,
    Fact::WroteAtAChainsEnd,
    Fact::ShutAtAChainsEnd,
    Fact::NamedAtAChainsEnd,
    Fact::WentWithTheRelease,
    Fact::UnlinkedUnderItsChain,
    Fact::StoppedUnderAChain,
    Fact::OwedARound,
];

/// And one beside a network that answers later.
const LATER: [Fact; 7] = [
    Fact::NamedAtAnUnusedBuffer,
    Fact::WrittenForNobody,
    Fact::WrittenForAHeldLink,
    Fact::WrittenForANamedTid,
    Fact::WrittenWhileTheKeyWas,
    Fact::NamedAtAChainsEnd,
    Fact::WroteAtAChainsEnd,
];

/// Run the search at `bounds` behind the steps `from`, print its size and problems, and hold that nothing was
/// wrong and that each fact of `must` was reached.
fn run(from: &[Move], bounds: Bounds, reach: Reach, ceiling: usize, must: &[Fact]) {
    let found = search(from, bounds, reach, ceiling);
    std::println!(
        "search {bounds:?} behind {from:?}, {reach:?}: {} states, {} ways, depth {}",
        found.nodes,
        found.ways,
        found.depth,
    );
    for (problem, path) in &found.problems {
        std::println!("PROBLEM {problem}\n    by {path}");
    }
    std::println!("    reached {:?}", found.reached);
    assert!(found.problems.is_empty());
    let missing: Vec<&Fact> = must
        .iter()
        .filter(|fact| !found.reached.contains(fact))
        .collect();
    assert!(missing.is_empty(), "the search did not reach {missing:?}");
}

/// The search in the ordinary test run. A window is full, and a round is owed, with one MSDU more:
/// in the wide bounds, which are the model's.
/// The short run has it whole at these bounds.
#[test]
fn every_order_of_the_station_engines_sections_keeps_its_properties() {
    run(
        &[],
        Bounds {
            offers: 2,
            losses: 1,
            requests: 5,
            pace: Pace::AtOnce,
        },
        Reach::Whole,
        ORDINARY_CEILING,
        &EVERY
            .into_iter()
            .filter(|fact| {
                !matches!(
                    fact,
                    Fact::TheWindowWasFull | Fact::LayPastTheWindow | Fact::OwedARound
                )
            })
            .collect::<Vec<_>>(),
    );
}

/// Three MSDUs wait as an agreement of two begins: two go, and the third lies behind them and does not go.
#[test]
fn what_is_gathered_past_the_window_waits_for_it() {
    let mut path = [Ask::Flows, Ask::Link, Ask::Sequence(0)]
        .into_iter()
        .map(Move::Asked)
        .collect::<Vec<_>>();
    path.extend([Move::Offer(0); 3]);
    path.extend([Ask::Agree(0), Ask::OpenGate].map(Move::Asked));
    run(
        &path,
        Bounds {
            offers: 3,
            losses: 0,
            requests: 5,
            pace: Pace::AtOnce,
        },
        Reach::Moves(path.len() + 2),
        ORDINARY_CEILING,
        &[Fact::AnAggregateWent, Fact::LayPastTheWindow],
    );
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn every_order_of_the_station_engines_sections_at_the_wide_bounds() {
    run(
        &[],
        Bounds {
            offers: 3,
            losses: 1,
            requests: 5,
            pace: Pace::AtOnce,
        },
        Reach::Whole,
        ORDINARY_CEILING,
        &EVERY,
    );
}

/// The same with a network that answers each grant at a later step, or never: whatever
/// happens between a grant and its answer (a link's end, a key, a hold, a stop), each buffer
/// comes back to one place and nothing waits that nobody moves.
fn beside_a_network_that_answers_later_as_far_as(reach: Reach) {
    run(
        &[],
        Bounds {
            offers: 2,
            losses: 0,
            requests: 5,
            pace: Pace::Later,
        },
        reach,
        ORDINARY_CEILING,
        &LATER,
    );
}

/// The short run has every order of the first 8 moves.
#[test]
fn every_order_beside_a_network_that_answers_later() {
    beside_a_network_that_answers_later_as_far_as(Reach::Moves(8));
}

#[test]
#[ignore = "the full run"]
fn every_order_beside_a_network_that_answers_later_whole() {
    beside_a_network_that_answers_later_as_far_as(Reach::Whole);
}

/// Every order behind a transmit agreement of a link that is held as what it owes is asked: the
/// BlockAckReq of a frame that was given up under the hold goes with the release, and none
/// before.
fn hold_under_an_agreement(requests: u8, reach: Reach) {
    let agreed = [
        Ask::Flows,
        Ask::OpenGate,
        Ask::Link,
        Ask::Sequence(1),
        Ask::Agree(1),
    ]
    .map(Move::Asked);
    run(
        &agreed,
        Bounds {
            offers: 2,
            losses: 1,
            requests,
            pace: Pace::AtOnce,
        },
        reach,
        ORDINARY_CEILING,
        &[
            Fact::AskedToMove,
            Fact::WentWithTheRelease,
            Fact::AskedWithTheRelease,
        ],
    );
}

/// The short run has every order of the first 5 moves.
#[test]
fn every_order_of_a_hold_under_an_agreement() {
    hold_under_an_agreement(7, Reach::Moves(5));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn every_order_of_a_hold_under_an_agreement_at_the_wide_bounds() {
    hold_under_an_agreement(8, Reach::Whole);
}

/// The search at the bounds the model's mutants run at (two links and an
/// agreement on the second need six requests). Named, not run by default:
/// its size and time are in the pull request.
#[test]
#[ignore = "the mutants' bounds: run by name"]
fn every_order_at_the_mutants_bounds() {
    run(
        &[],
        Bounds {
            offers: 3,
            losses: 1,
            requests: 6,
            pace: Pace::AtOnce,
        },
        Reach::Whole,
        NAMED_CEILING,
        &EVERY,
    );
}

/// The bounds where the window binds: a fourth MSDU behind a full window,
/// as the model's mutant of the intake's window check is run at.
#[test]
#[ignore = "the window's bounds: run by name"]
fn every_order_at_the_windows_bounds() {
    run(
        &[],
        Bounds {
            offers: 4,
            losses: 1,
            requests: 5,
            pace: Pace::AtOnce,
        },
        Reach::Whole,
        NAMED_CEILING,
        &EVERY,
    );
}

/// The bounds where a frame spends every attempt: two losses, as the
/// model's mutant of the attempts is run at.
#[test]
#[ignore = "the attempts' bounds: run by name"]
fn every_order_at_the_attempts_bounds() {
    run(
        &[],
        Bounds {
            offers: 3,
            losses: 2,
            requests: 6,
            pace: Pace::AtOnce,
        },
        Reach::Whole,
        NAMED_CEILING,
        &EVERY,
    );
}
