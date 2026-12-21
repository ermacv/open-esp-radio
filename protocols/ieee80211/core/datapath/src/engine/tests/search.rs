//! Every order of a station engine's sections over the model port, as
//! `design/engine-model.py` searches its model, at its bounds: two TIDs of
//! one access category, a window of two, three subframes an aggregate, a
//! pool of three, a budget of two, two attempts a frame; three MSDUs
//! offered, one loss, four requests.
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
//! The port's book holds what was laid: an MSDU's memory comes home when
//! its frame is laid, so the book's frames are read by the MSDU names their
//! payloads carry.

use super::*;
use oer_protocols_ieee80211_contracts_port::{ChainLength, GateClosed};
use oer_protocols_ieee80211_testing_model::StationModel;
use oer_protocols_ieee80211_testing_model::Went;
use std::string::String;
use std::time::Instant as Clock;

const TIDS: [WmmUserPriority; 2] = [WmmUserPriority::UP0, WmmUserPriority::UP3];
const WINDOW: u16 = 2;
const CAPACITY: u16 = 3;
const POOL: usize = 3;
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
    /// The link's key changes (its installation, or a rekey).
    ChangeKey,
    /// The link's installed key is removed (a leave).
    RemoveKey,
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
    /// The pump's turn: a round owed, or what waits for the air polled.
    Turn,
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
    engine: &'w mut StationEngine<'id, POOL>,
    around: Around<'id, StationModel>,
    /// The radio runs: a data's stop stops it and starts it again.
    running: Option<oer_protocols_ieee80211_contracts_port::Running<'id>>,
    right: oer_protocols_ieee80211_contracts_port::StopRight<'id>,
    /// The controller's, while closed.
    gate: Option<GateClosed<'id>>,
    left: Bounds,
    offered: u32,
    /// What the last move owed.
    owed: Rest,
    stop: Stop,
    /// A close asked (or a stop with the gate lent), no `gate_closed` yet.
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
    problems: Vec<&'static str>,
}

impl<'w, 'id> World<'w, 'id> {
    fn new(
        run: Running<'id, StationModel>,
        slot: &'w mut MaybeUninit<StationEngine<'id, POOL>>,
        bounds: Bounds,
    ) -> Self {
        let Running {
            port,
            data: rights,
            gate,
            running,
            right,
        } = run;
        Self {
            engine: StationEngine::place(slot, BUDGET, POLICY, rights),
            around: Around::new(port, Net::new()),
            running: Some(running),
            right,
            gate: Some(gate),
            left: bounds,
            offered: 0,
            owed: Rest::Wake(None),
            stop: Stop::NotAsked,
            agreed: [false; 2],
            hold: None,
            tids: Vec::new(),
            checked: 0,
            link_from: (0, 0),
            closing: Awaited::No,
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
            problems: Vec::new(),
        }
    }

    fn flowing(&mut self) -> bool {
        matches!(self.engine.data(), DataPlace::Flowing(_))
    }

    fn linked(&mut self) -> bool {
        match self.engine.data() {
            DataPlace::Flowing(mut flowing) => {
                matches!(flowing.peer(ACCESS_POINT), PeerPlace::Linked(_))
            }
            DataPlace::Stopped(_) => false,
        }
    }

    fn held(&mut self) -> bool {
        match self.engine.data() {
            DataPlace::Flowing(mut flowing) => match flowing.peer(ACCESS_POINT) {
                PeerPlace::Linked(mut linked) => linked.is_held(),
                PeerPlace::Free(_) => false,
            },
            DataPlace::Stopped(_) => false,
        }
    }

    /// The named TID's place, by the view: none named, its number not told,
    /// or told.
    fn naming(&mut self) -> Option<Naming> {
        match self.engine.data() {
            DataPlace::Flowing(mut flowing) => match flowing.peer(ACCESS_POINT) {
                PeerPlace::Linked(mut linked) => Some(match linked.naming() {
                    NamePlace::Unnamed(_) => Naming::Unnamed,
                    NamePlace::Draining(draining) => Naming::Draining(tid_index(draining.tid())),
                    NamePlace::Named(named) => Naming::Named(tid_index(named.tid())),
                }),
                PeerPlace::Free(_) => None,
            },
            DataPlace::Stopped(_) => None,
        }
    }

    fn gate_open(&mut self) -> bool {
        match self.engine.data() {
            DataPlace::Flowing(mut flowing) => matches!(flowing.gate(), GatePlace::Open(_)),
            DataPlace::Stopped(_) => false,
        }
    }

    /// Whether the gate is open or its closing runs.
    fn gate_not_closed(&mut self) -> bool {
        match self.engine.data() {
            DataPlace::Flowing(mut flowing) => !matches!(flowing.gate(), GatePlace::Shut(_)),
            DataPlace::Stopped(_) => self.gate.is_none(),
        }
    }

    /// Whether the key's place admits a change.
    fn key_idle(&mut self) -> bool {
        match self.engine.data() {
            DataPlace::Flowing(mut flowing) => match flowing.peer(ACCESS_POINT) {
                PeerPlace::Linked(mut linked) => matches!(linked.key(), KeyPlace::Idle(_)),
                PeerPlace::Free(_) => false,
            },
            DataPlace::Stopped(_) => false,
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
        if self.on_air() {
            moves.push(Move::Ended(Answer::Ack));
            if self.left.losses > 0 {
                moves.push(Move::Ended(Answer::NoAck));
                let aggregate = self
                    .around
                    .port
                    .published()
                    .last()
                    .is_some_and(|went| went.single == Went::Aggregate);
                if aggregate {
                    moves.push(Move::Ended(Answer::First));
                    moves.push(Move::Ended(Answer::AllButFirst));
                }
            }
        }
        if self.left.requests > 0 {
            moves.extend(self.requests().into_iter().map(Move::Asked));
        }
        // A waiting write's end, the gate's closing and a stop's answer wait
        // for the air to be quiet, as the model's "gate_closed" and
        // "command_done": a turn before it changes nothing.
        if self.owed == Rest::Round || (self.awaits_an_end() && !self.on_air()) {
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
            for tid in 0..TIDS.len() {
                // An agreement begins where the view offers it: on the TID
                // whose named number was told.
                if self.agreed[tid] {
                    asks.push(Ask::EndAgreement(tid));
                } else if naming == Some(Naming::Named(tid)) {
                    asks.push(Ask::Agree(tid));
                }
                if naming == Some(Naming::Unnamed) {
                    asks.push(Ask::Sequence(tid));
                }
            }
        }
        if linked && held {
            asks.extend([Ask::Release, Ask::Unlink]);
        }
        if linked && self.key_idle() {
            asks.push(Ask::ChangeKey);
            if self.key == KeyTold::Installed {
                asks.push(Ask::RemoveKey);
            }
        }
        if matches!(naming, Some(Naming::Draining(_) | Naming::Named(_))) {
            asks.push(Ask::Named);
        }
        if flowing && self.gate_open() {
            asks.push(Ask::CloseGate);
        }
        if flowing && self.gate.is_some() {
            asks.push(Ask::OpenGate);
        }
        if !flowing && self.stop == Stop::Stopped {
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
                Some(
                    self.engine
                        .transmitted(TxFacts::DUE, Signal::Quiet, &mut self.around.turn()),
                )
            }
            Move::Asked(ask) => {
                self.left.requests -= 1;
                self.ask(ask)
            }
            Move::Turn => Some(self.engine.round(&mut self.around.turn())),
        };
        self.owed = rest.unwrap_or(Rest::Wake(None));
        if let Some(gate) = self.around.told.gate.take() {
            self.gate = Some(gate);
            self.closing = Awaited::No;
        }
        for end in &self.around.told.keys[self.keys_told..] {
            self.keying = Awaited::No;
            self.key = match end {
                KeyEnd::Installed => KeyTold::Installed,
                KeyEnd::Removed => KeyTold::Empty,
            };
        }
        self.keys_told = self.around.told.keys.len();
        for (tid, number) in self.around.told.named.drain(..) {
            let tid = tid_index(tid);
            if self.hold != Some(tid) {
                self.problems
                    .push("a number was told for a TID nobody named");
            }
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
        self.check_step(&before, step);
        self.check(rest);
    }

    /// What a step is checked against: the world before it.
    fn before(&self) -> Before {
        let laid = laid(&self.around);
        let quiet = !self.on_air();
        let kept = laid
            .iter()
            .copied()
            .filter(|id| quiet && self.aired_of(*id) > 0)
            .collect();
        let single = match self.around.port.published().last() {
            Some(went) if !quiet && went.single == Went::Single => {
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
        // is released.
        let unholds = matches!(action, Move::Asked(Ask::Agree(_) | Ask::Named));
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
        if before.keying == Awaited::Yes
            && self.keying == Awaited::Yes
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

    /// No MSDU numbered beyond its TID's window is in the book: the window
    /// begins at the oldest number the book holds of the TID, and one
    /// beyond it waits in its queue.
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
                self.problems
                    .push("an MSDU numbered beyond its TID's window is in the book");
            }
        }
    }

    /// A TID held by its window moves when its frames in the book
    /// settle: with none there, the air quiet and nothing awaited, its
    /// queued MSDUs go.
    fn check_blocked(&mut self, laid: &[u32]) {
        if self.owed == Rest::Round
            || self.on_air()
            || self.awaits_an_end()
            || self.hold.is_some()
            || !self.linked()
            || self.held()
            || !self.gate_open()
        {
            return;
        }
        let home = &self.around.net.home();
        let waiting: Vec<u32> = self.around.net.offered();
        for tid in 0..TIDS.len() {
            let mut ids = (1..=self.offered).filter(|id| self.tids[*id as usize - 1] == tid);
            let queued = ids
                .clone()
                .any(|id| !home.contains(&id) && !waiting.contains(&id));
            let in_book = ids.any(|id| laid.contains(&id));
            if self.agreed[tid] && queued && !in_book {
                self.problems
                    .push("a TID is blocked by its window and nothing can move it");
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
        let mut turn = self.around.turn();
        let refused = "a request the engine's state admits was refused";
        let answer = match ask {
            Ask::Flows => {
                let DataPlace::Stopped(data) = self.engine.data() else {
                    self.problems.push(refused);
                    return None;
                };
                self.stop = Stop::NotAsked;
                let _ = data.flows();
                return None;
            }
            Ask::CloseGate | Ask::OpenGate => {
                let DataPlace::Flowing(mut flowing) = self.engine.data() else {
                    self.problems.push(refused);
                    return None;
                };
                match (ask, flowing.gate()) {
                    (Ask::CloseGate, GatePlace::Open(open)) => {
                        self.closing = Awaited::Yes;
                        Some(open.close(&mut turn))
                    }
                    (Ask::OpenGate, GatePlace::Shut(shut)) => {
                        let gate = self.gate.take()?;
                        Some(shut.open(gate, &mut turn))
                    }
                    _ => None,
                }
            }
            Ask::Link => {
                let DataPlace::Flowing(mut flowing) = self.engine.data() else {
                    self.problems.push(refused);
                    return None;
                };
                let PeerPlace::Free(free) = flowing.peer(ACCESS_POINT) else {
                    self.problems.push(refused);
                    return None;
                };
                let owed = free.link(station_link(ATTEMPTS, HOUR), &mut turn);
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
                let DataPlace::Flowing(mut flowing) = self.engine.data() else {
                    self.problems.push(refused);
                    return None;
                };
                let PeerPlace::Linked(mut linked) = flowing.peer(ACCESS_POINT) else {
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
                            Some(named.tx_agreement(WINDOW, &mut turn))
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
                    Ask::ChangeKey => match linked.key() {
                        KeyPlace::Idle(idle) => {
                            self.keying = Awaited::Yes;
                            Some(idle.change(key_change(1), &mut turn))
                        }
                        KeyPlace::Changing(_) => {
                            self.problems.push(refused);
                            None
                        }
                    },
                    Ask::RemoveKey => match linked.key() {
                        KeyPlace::Idle(idle) => {
                            self.keying = Awaited::Yes;
                            Some(idle.remove(&mut turn))
                        }
                        KeyPlace::Changing(_) => {
                            self.problems.push(refused);
                            None
                        }
                    },
                    _ => None,
                }
            }
        };
        if ask == Ask::Link {
            self.engine.aggregate_rate(&AggregateRate {
                rate: ht(),
                max_subframes: CAPACITY,
                max_length: 65_535,
            });
        }
        answer
    }

    /// Whether the world awaits an end it asked for: a key's write that
    /// waits, or the gate's closing.
    fn awaits_an_end(&self) -> bool {
        self.keying == Awaited::Yes || self.closing == Awaited::Yes
    }

    /// The installation's halt: the data's stop, at once, then the
    /// radio's stop with the places' rest, and its start again.
    fn stop_data(&mut self) {
        let keys = self.around.told.keys.len();
        let lost = self.lost();
        // The frames of the chain on the air at the stop.
        let aired = match self.around.port.published().last() {
            Some(went) if self.on_air() => went.frames.len(),
            _ => 0,
        };
        let DataPlace::Flowing(flowing) = self.engine.data() else {
            self.problems.push("a stop of stopped data was asked");
            return;
        };
        flowing.stop(&mut self.around.turn());
        if !matches!(self.engine.data(), DataPlace::Stopped(_)) {
            self.problems.push("the data's stop did not answer at once");
        }
        // The stop is the end of the run's keys: it tells none, and a
        // write that waited is not written.
        if self.around.told.keys.len() != keys {
            self.problems.push("a stop told a key's end");
        }
        self.keying = Awaited::No;
        self.key = KeyTold::Empty;
        let Some(running) = self.running.take() else {
            self.problems
                .push("the radio did not run at the data's stop");
            return;
        };
        let engine = &mut *self.engine;
        let told = &mut self.around.told;
        let seen = &mut self.around.seen;
        let running = crate::model::cycle(
            &mut self.around.port,
            running,
            &mut self.right,
            |port, stopped| {
                if let DataPlace::Stopped(mut data) = engine.data() {
                    data.rest(stopped, port, seen, told);
                }
            },
        );
        self.running = Some(running);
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
    fn places(&mut self) -> (Vec<u32>, Vec<u32>, usize) {
        let laid = laid(&self.around);
        let waiting = self.around.net.offered();
        (laid, waiting, self.engine.queued())
    }

    fn check(&mut self, rest: Option<Rest>) {
        let (laid, waiting, queued) = self.places();
        let home = &self.around.net.home();
        // Memory comes home once: every offered MSDU is in exactly one place,
        // and what the book holds came home when it was laid.
        let mut sorted = home.clone();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() != home.len() {
            self.problems.push("an MSDU came home twice");
        }
        if laid.iter().any(|id| !home.contains(id)) {
            self.problems.push("an MSDU is in the book and not home");
        }
        if home.len() + waiting.len() + queued != self.offered as usize {
            self.problems.push("an MSDU is in two places or in none");
        }
        // A stop from every state.
        if self.stop == Stop::Stopped && !self.flowing() {
            if queued != 0 || !laid.is_empty() {
                self.problems.push("the data stopped with frames left");
            }
            if self.gate_not_closed() {
                self.problems
                    .push("the data stopped with the gate not closed");
            }
            if self.linked() {
                self.problems.push("the data stopped with a link left");
            }
        }
        if !self.linked() && queued != 0 {
            self.problems.push("a link ended with its MSDUs waiting");
        }
        // A key is written only while nothing protected is on the air: what
        // the port's barrier held is the engine's own wait now.
        if self.around.port.counts().keys_under_air != 0 {
            self.problems
                .push("a key was written under a protected chain on the air");
        }
        // Order a TID: each link's first transmissions of a TID carry
        // consecutive numbers, a number a sequence request took aside.
        self.check_order();
        // Nothing waits for a call nobody makes.
        if rest == Some(Rest::Wake(None)) && !self.awaits_an_end() && self.flowing() {
            let before = (
                self.around.net.home().len(),
                self.around.port.published().len(),
                self.places(),
            );
            let again = self.engine.round(&mut self.around.turn());
            let after = (
                self.around.net.home().len(),
                self.around.port.published().len(),
                self.places(),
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
        let waiting: Vec<u32> = self.around.net.offered();
        std::format!(
            "{:?}|{}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}",
            (self.left.offers, self.left.losses, self.left.requests),
            self.offered,
            self.owed,
            self.stop,
            self.agreed,
            self.hold,
            self.gate.is_some(),
            self.tids,
            waiting,
            home,
            self.next,
            (&self.named, self.carried),
            self.link_from,
            (self.closing, self.keying, self.key),
            (self.generation, &self.born, &self.aired),
            self.engine.key(),
            self.around.port.state_key(),
        )
    }
}

/// What a replayed path found at its last step.
struct Visit {
    problems: Vec<&'static str>,
    moves: Vec<Move>,
    key: String,
}

fn replay(path: &[Move], bounds: Bounds) -> Visit {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let mut world = World::new(run, &mut slot, bounds);
        for (index, step) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*step);
        }
        Visit {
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
    pub problems: Vec<(&'static str, String)>,
}

pub(super) fn search(bounds: Bounds, ceiling: usize) -> Found {
    let mut found = Found {
        nodes: 0,
        ways: 0,
        depth: 0,
        problems: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<Vec<Move>> = std::vec![Vec::new()];
    while let Some(path) = stack.pop() {
        let visit = replay(&path, bounds);
        found.ways += 1;
        found.depth = found.depth.max(path.len());
        for problem in visit.problems {
            if !found.problems.iter().any(|(seen, _)| *seen == problem) {
                found.problems.push((problem, std::format!("{path:?}")));
            }
        }
        // A state reached before is not explored again; the step into it
        // was checked above.
        if !seen.insert(visit.key) {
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
            stack.push(child);
        }
    }
    found
}

/// The most nodes a search at the ordinary bounds visits (about 12 000
/// today) and one at named bounds: ceilings against an explosion, several
/// times what they take, never a pinned figure.
const ORDINARY_CEILING: usize = 100_000;
const NAMED_CEILING: usize = 3_000_000;

/// Run the search at `bounds`, print its size, time and problems.
fn run(bounds: Bounds, ceiling: usize) {
    let start = Clock::now();
    let found = search(bounds, ceiling);
    std::println!(
        "search {bounds:?}: {} states, {} ways, depth {}, {:?}",
        found.nodes,
        found.ways,
        found.depth,
        start.elapsed()
    );
    for (problem, path) in &found.problems {
        std::println!("PROBLEM {problem}\n    by {path}");
    }
    assert!(found.problems.is_empty());
}

/// The search at the model's bounds, in the ordinary test run.
#[test]
fn every_order_of_the_station_engines_sections_keeps_its_properties() {
    run(
        Bounds {
            offers: 3,
            losses: 1,
            requests: 4,
        },
        ORDINARY_CEILING,
    );
}

/// The search at the bounds the model's mutants run at (two links and an
/// agreement on the second need six requests). Named, not run by default:
/// its size and time are in the pull request.
#[test]
#[ignore = "the mutants' bounds: run by name"]
fn every_order_at_the_mutants_bounds() {
    run(
        Bounds {
            offers: 3,
            losses: 1,
            requests: 6,
        },
        NAMED_CEILING,
    );
}

/// The bounds where the window binds: a fourth MSDU behind a full window,
/// as the model's mutant of the intake's window check is run at.
#[test]
#[ignore = "the window's bounds: run by name"]
fn every_order_at_the_windows_bounds() {
    run(
        Bounds {
            offers: 4,
            losses: 1,
            requests: 4,
        },
        NAMED_CEILING,
    );
}

/// The bounds where a frame spends every attempt: two losses, as the
/// model's mutant of the attempts is run at.
#[test]
#[ignore = "the attempts' bounds: run by name"]
fn every_order_at_the_attempts_bounds() {
    run(
        Bounds {
            offers: 3,
            losses: 2,
            requests: 6,
        },
        NAMED_CEILING,
    );
}
