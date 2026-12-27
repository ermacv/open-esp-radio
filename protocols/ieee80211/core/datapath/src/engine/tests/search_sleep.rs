//! Every order of a client's sleep beside one that listens, over a network that answers a grant
//! later and may drop what it said waits: MSDUs of two access categories offered, answers,
//! chains that end or miss, and the client sleeps, polls, wakes and leaves.
//!
//! What a poll may bring is kept here apart from the engine, by the words of IEEE Std
//! 802.11-2024, 11.2.3.6:
//!
//! - `Z1`: a chain to a client that sleeps answers an open poll;
//! - `Z2`: a poll brings one MSDU, in a PPDU of its own, again after a miss and no other;
//! - `Z3`: it is of the highest access category that has one, and the reply to the client's ADDBA
//!   Request before them all, which waits and is brought as an MSDU is;
//! - `Z4`: it says that more waits whenever something does, and to a client that listens
//!   nothing says so;
//! - `Z5`: nothing that may go waits beside a free queue with no answer outstanding;
//! - `Z7`: a poll that nothing waits for is answered by a Null, and one that something does by none;
//! - `Z6`: no MSDU is lost but what waited for the client that left.

use super::receive::{meta, uplink};
use super::search_both::{Reach, Visit, search};
use super::sleep::{Beside, Two, ends, polls, says, sent};
use super::*;

/// The one instant of the world: no MSDU ends by its age, and when it was laid is history.
const NOW: u64 = 1_000;
/// The other client's MSDU.
const B: (u32, WmmUserPriority) = (11, WmmUserPriority::UP0);

/// How far a search goes.
#[derive(Clone, Copy)]
struct Bounds {
    /// The priorities of the MSDUs of the client that sleeps, which are named from 1.
    a: &'static [WmmUserPriority],
    /// Whether the other client has one.
    b: bool,
    losses: u8,
    sleeps: u8,
    polls: u8,
    drops: u8,
    /// How often the client asks for a receive agreement.
    asks: u8,
}

/// Beside another client, in one access category.
const BESIDE: Bounds = Bounds {
    a: &[WmmUserPriority::UP0; 2],
    b: true,
    losses: 1,
    sleeps: 1,
    polls: 2,
    drops: 0,
    asks: 0,
};
/// The same with a sleep behind a sleep and one MSDU more: some 50 000 states.
const BESIDE_WIDE: Bounds = Bounds {
    a: &[WmmUserPriority::UP0; 3],
    sleeps: 2,
    ..BESIDE
};

/// Alone, in two categories.
const ALONE: Bounds = Bounds {
    a: TWO_CATEGORIES,
    b: false,
    losses: 1,
    sleeps: 1,
    polls: 2,
    drops: 1,
    asks: 0,
};
/// The same with a sleep behind a sleep: some 30 000 states.
const ALONE_WIDE: Bounds = Bounds { sleeps: 2, ..ALONE };
const TWO_CATEGORIES: &[WmmUserPriority] = &[
    WmmUserPriority::UP0,
    WmmUserPriority::UP6,
    WmmUserPriority::UP0,
];

/// Alone, with a reply that it is owed beside its data.
const ANSWERED: Bounds = Bounds {
    a: &[WmmUserPriority::UP0, WmmUserPriority::UP6],
    b: false,
    losses: 1,
    sleeps: 1,
    polls: 2,
    drops: 0,
    asks: 1,
};
/// The same with one MSDU more: some 19 000 states.
const ANSWERED_WIDE: Bounds = Bounds {
    a: TWO_CATEGORIES,
    ..ANSWERED
};

/// The name of the reply among client A's frames, of the highest category.
const REPLY: u32 = 0;
/// The name of the Null that answers a poll which finds nothing, of that category too.
const NULL: u32 = 10;

const CATEGORIES: [WmmAccessCategory; 2] = [BEST_EFFORT, WmmAccessCategory::Voice];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    OffersA,
    OffersB,
    /// The network answers its oldest grant.
    Answers,
    /// The network drops the last MSDU of client A that waits there.
    Drops,
    /// The chain of the category ends, delivered or missed.
    Ends(WmmAccessCategory, bool),
    Sleeps,
    Wakes,
    Polls,
    /// It asks for a receive agreement, and says how it is.
    Asks,
    Leaves,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    SleptOverALaidFrame,
    SleptOverAGrant,
    /// The chain on the air as the client fell asleep missed, and its frame waits.
    MissedAsItSlept,
    /// The other client's chain went past what the sleeper has laid.
    PastASleeper,
    /// A poll came while the answer to another was on the air.
    PolledAsItWent,
    /// A poll was answered once the network had written.
    AnsweredByALateNetwork,
    /// What a poll was to bring was not there, or was gone: a Null went.
    AnsweredByNothing,
    /// A chain from before the sleep was delivered as the poll was owed.
    AnsweredByAnother,
    /// The answer missed and went again.
    WentAgain,
    WokeAsItWent,
    WokeToWhatWaited,
    LeftAsItWent,
    /// A poll brought the reply.
    AnsweredByTheReply,
    /// Another brought the data that waited behind it.
    AnsweredBehindTheReply,
    /// A poll brought data, with no reply before.
    AnsweredByData,
}

/// How client A is, as its own frames said.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Is {
    Awake,
    Asleep(Open),
    Gone,
}

/// The poll that is open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Open {
    None,
    /// Nothing went for it yet.
    Asked,
    /// Nothing waits that it could bring: a Null is to say so.
    Empty,
    /// This MSDU did.
    By(u32),
}

struct World<'w, 'id> {
    engine: &'w mut Two<'w, 'id>,
    around: Beside<'id>,
    /// What is left to happen, and the priorities.
    left: Bounds,
    /// Whether the network dropped an MSDU.
    dropped: bool,
    offered: usize,
    /// Whether the client is owed a reply, on the air or not.
    owed: bool,
    /// Whether a poll brought it: history, which no state has.
    replied: bool,
    is: Is,
    /// The MSDU on the air to client A as it fell asleep.
    slept_over: Option<u32>,
    /// The chains read so far.
    read: usize,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

fn of_a(id: u32) -> bool {
    id < B.0
}

impl World<'_, '_> {
    fn category(&self, id: u32) -> WmmAccessCategory {
        if matches!(id, REPLY | NULL) {
            return WmmAccessCategory::Voice;
        }
        let tid = if of_a(id) {
            self.left.a[id as usize - 1]
        } else {
            B.1
        };
        tid.access_category()
    }

    /// Each publication ([`sent`]), the reply by its name.
    fn chains(&self) -> Vec<(Vec<u32>, bool, bool)> {
        let mut chains = sent(&self.around);
        let published = self.around.port.published().iter();
        for ((ids, ..), went) in chains.iter_mut().zip(published) {
            if ids.is_empty() {
                ids.push(if went.frames[0][0] == 0xc8 {
                    NULL
                } else {
                    REPLY
                });
            }
        }
        chains
    }

    /// The MSDU on the air in `of`.
    fn on_air(&self, of: WmmAccessCategory) -> Option<u32> {
        if self.around.port.air(TxContender::Category(of)) == HardwareIs::Free {
            return None;
        }
        let went = self.chains();
        let ids = went.iter().rev().flat_map(|(ids, ..)| ids);
        ids.copied().find(|id| self.category(*id) == of)
    }

    fn a_on_air(&self) -> Option<u32> {
        let on_air = CATEGORIES.iter().filter_map(|of| self.on_air(*of));
        on_air.into_iter().find(|id| of_a(*id))
    }

    /// The MSDUs in the port that are not on the air.
    fn laid(&self) -> Vec<u32> {
        let mut laid = laid(&self.around);
        laid.retain(|id| CATEGORIES.iter().all(|of| self.on_air(*of) != Some(*id)));
        laid
    }

    /// Those of client A that wait, here or at the network.
    fn a_waits(&self) -> Vec<u32> {
        let mut waits = self.laid();
        waits.extend(self.around.net.offered());
        waits.retain(|id| of_a(*id));
        waits.extend(self.reply_waits());
        waits
    }

    /// The reply, while it waits.
    fn reply_waits(&self) -> Option<u32> {
        (self.owed && self.on_air(WmmAccessCategory::Voice) != Some(REPLY)).then_some(REPLY)
    }

    /// Whether a buffer is with the network for client A.
    fn granted(&self) -> bool {
        let mut held = self.around.net.held.iter();
        held.any(|grant| grant.peer().to_u8() == 0)
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.offered < self.left.a.len() && self.is != Is::Gone {
            moves.push(Move::OffersA);
        }
        if self.left.b {
            moves.push(Move::OffersB);
        }
        if !self.around.net.held.is_empty() {
            moves.push(Move::Answers);
        }
        if self.left.drops > 0 && self.around.net.offered().iter().any(|id| of_a(*id)) {
            moves.push(Move::Drops);
        }
        for of in CATEGORIES {
            if self.on_air(of).is_some() {
                moves.push(Move::Ends(of, true));
                if self.left.losses > 0 {
                    moves.push(Move::Ends(of, false));
                }
            }
        }
        if self.left.asks > 0 && self.is != Is::Gone {
            moves.push(Move::Asks);
        }
        match self.is {
            Is::Awake if self.left.sleeps > 0 => moves.extend([Move::Sleeps, Move::Leaves]),
            Is::Awake => moves.push(Move::Leaves),
            Is::Asleep(_) => {
                moves.extend([Move::Wakes, Move::Leaves]);
                if self.left.polls > 0 {
                    moves.push(Move::Polls);
                }
            }
            Is::Gone => {}
        }
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = NOW;
        let before = (self.is, self.a_on_air(), self.a_waits());
        match action {
            Move::OffersA => {
                let tid = self.left.a[self.offered];
                self.offered += 1;
                self.around.net.offer(self.offered as u32, tid, CLIENT_A);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::OffersB => {
                self.left.b = false;
                self.around.net.offer(B.0, B.1, CLIENT_B);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Answers => {
                self.around.net.answer_oldest();
                let _ = self.engine.offered(&mut self.around.turn());
                if before.0 == Is::Asleep(Open::Asked) && self.a_on_air().is_some() {
                    self.reached.push(Fact::AnsweredByALateNetwork);
                }
            }
            Move::Drops => {
                self.left.drops -= 1;
                self.dropped = true;
                let waiting = &mut self.around.net.waiting;
                let last = waiting.iter().rposition(|(id, _)| of_a(*id)).unwrap();
                let _ = waiting.remove(last);
            }
            Move::Ends(of, delivered) => self.ends(of, delivered),
            Move::Sleeps => self.falls_asleep(),
            Move::Wakes => {
                let Is::Asleep(open) = self.is else {
                    unreachable!("it sleeps");
                };
                if matches!(open, Open::By(_)) && before.1.is_some() {
                    self.reached.push(Fact::WokeAsItWent);
                }
                if !before.2.is_empty() {
                    self.reached.push(Fact::WokeToWhatWaited);
                }
                self.is = Is::Awake;
                self.slept_over = None;
                let _ = says(
                    &mut *self.engine,
                    &mut self.around,
                    CLIENT_A,
                    StaPowerManagement::Active,
                );
            }
            Move::Polls => {
                self.left.polls -= 1;
                if matches!(self.is, Is::Asleep(Open::By(_))) && before.1.is_some() {
                    self.reached.push(Fact::PolledAsItWent);
                }
                polls(&mut *self.engine, &mut self.around);
                // What the network said to wait counts until its answer.
                if self.is == Is::Asleep(Open::None) {
                    self.is = Is::Asleep(Open::Asked);
                }
            }
            Move::Asks => {
                self.left.asks -= 1;
                self.owed = true;
                let mut frame = super::receive::asks(CLIENT_A, 0);
                if self.is != Is::Awake {
                    frame[1] |= 0x10;
                }
                self.around.port.land(&frame, meta());
                let _ = self.engine.received(&mut self.around.turn());
            }
            Move::Leaves => {
                self.owed = false;
                if matches!(self.is, Is::Asleep(Open::By(_))) && before.1.is_some() {
                    self.reached.push(Fact::LeftAsItWent);
                }
                self.is = Is::Gone;
                let mut data = ap_flowing(&mut *self.engine);
                let PeerPlace::Linked(client) = data.client(Client::new(0).unwrap()) else {
                    panic!("client A is linked");
                };
                let _ = client.unlink(&mut self.around.turn());
            }
        }
        while self.engine.round(&mut self.around.turn()) == Rest::Round {}
        self.check();
    }

    fn falls_asleep(&mut self) {
        self.left.sleeps -= 1;
        self.slept_over = self.a_on_air();
        if self.laid().iter().any(|id| of_a(*id)) {
            self.reached.push(Fact::SleptOverALaidFrame);
        }
        if self.granted() {
            self.reached.push(Fact::SleptOverAGrant);
        }
        self.is = Is::Asleep(Open::None);
        // The bit comes with data as well as with a Null.
        self.around.port.land(&uplink(0x1108, CLIENT_A), meta());
        let _ = self.engine.received(&mut self.around.turn());
    }

    fn ends(&mut self, of: WmmAccessCategory, delivered: bool) {
        let ended = self.on_air(of).unwrap();
        if delivered && ended == REPLY {
            self.owed = false;
            self.replied = self.is == Is::Asleep(Open::By(REPLY));
        }
        if !delivered {
            self.left.losses -= 1;
        }
        // Its plan has two transmissions, and one miss is all there is: a frame that
        // missed goes again.
        if delivered && self.is == Is::Asleep(Open::By(ended)) {
            self.is = Is::Asleep(Open::None);
        }
        if !delivered && self.slept_over == Some(ended) && matches!(self.is, Is::Asleep(_)) {
            self.reached.push(Fact::MissedAsItSlept);
        }
        // A chain from before the sleep, delivered while the poll is owed: the client takes it
        // for the answer.
        if delivered && of_a(ended) && matches!(self.is, Is::Asleep(Open::Asked | Open::Empty)) {
            self.is = Is::Asleep(Open::None);
            self.reached.push(Fact::AnsweredByAnother);
        }
        if self.slept_over == Some(ended) {
            self.slept_over = None;
        }
        let air = if delivered { Air::Ack } else { Air::NoAck };
        ends(&mut *self.engine, &mut self.around, of, air);
    }

    fn check(&mut self) {
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("a chain is not sealed by the key it names");
        }
        let waits = self.a_waits();
        for (ids, more, again) in self.chains().into_iter().skip(self.read) {
            let id = ids[0];
            if ids.len() != 1 {
                self.problems.push("Z2 two MSDUs in one PPDU");
            }
            if !of_a(id) {
                if matches!(self.is, Is::Asleep(_)) && !waits.is_empty() {
                    self.reached.push(Fact::PastASleeper);
                }
                continue;
            }
            // It is the last chain to the client, so what waits now waited then.
            let Is::Asleep(open) = self.is else {
                if more {
                    self.problems
                        .push("Z4 a client that listens is told of more");
                }
                continue;
            };
            match open {
                Open::None => self.problems.push("Z1 a chain to a client that sleeps"),
                Open::Asked if id == NULL && (!waits.is_empty() || self.granted()) => {
                    self.problems.push("Z7 a Null though something waits");
                }
                Open::Asked | Open::Empty if id == NULL => {
                    self.reached.push(Fact::AnsweredByNothing);
                }
                Open::Empty if id != REPLY => {
                    self.problems.push("Z7 what came behind the poll");
                }
                Open::Asked | Open::Empty => {
                    self.reached.push(match id {
                        REPLY => Fact::AnsweredByTheReply,
                        _ if self.replied => Fact::AnsweredBehindTheReply,
                        _ => Fact::AnsweredByData,
                    });
                    if waits.contains(&REPLY) {
                        self.problems.push("Z3 the reply waits behind data");
                    }
                    if waits.iter().any(|other| {
                        self.category(*other) == WmmAccessCategory::Voice
                            && self.category(id) == BEST_EFFORT
                    }) {
                        self.problems.push("Z3 a lower category went first");
                    }
                }
                Open::By(first) if first == id && again => self.reached.push(Fact::WentAgain),
                Open::By(_) => self.problems.push("Z2 a poll brought another MSDU"),
            }
            self.is = Is::Asleep(Open::By(id));
            if !waits.is_empty() && !more || waits.is_empty() && more && !self.dropped {
                self.problems.push("Z4 it does not say whether more waits");
            }
        }
        self.read = self.chains().len();
        let settled = self.around.net.held.is_empty();
        // Data from before the sleep answers it, or misses and waits. A frame of the engine's own is
        // no more than the Null that would go: it answers, or that does.
        let nothing = waits.is_empty()
            && !self.granted()
            && matches!(self.a_on_air(), None | Some(REPLY | NULL));
        if self.is == Is::Asleep(Open::Asked) && nothing {
            self.is = Is::Asleep(Open::Empty);
        }
        let mut goes = self.laid();
        goes.extend(self.around.net.offered());
        goes.extend(self.reply_waits());
        if self.on_air(WmmAccessCategory::Voice) != Some(NULL) {
            goes.push(NULL);
        }
        // An open poll that was answered waits for its own MSDU alone.
        goes.retain(|id| {
            !of_a(*id)
                || match self.is {
                    Is::Awake | Is::Asleep(Open::Asked) => *id != NULL,
                    Is::Asleep(Open::Empty) => matches!(*id, NULL | REPLY),
                    Is::Asleep(Open::By(first)) => *id == first,
                    Is::Asleep(Open::None) | Is::Gone => false,
                }
        });
        let free = |id: &u32| self.on_air(self.category(*id)).is_none();
        if settled && goes.iter().any(free) && !self.polled_elsewhere(&goes) {
            self.problems
                .push("Z5 what may go waits beside a free queue");
        }
        if self.is != Is::Gone && !self.around.seen.0.is_empty() {
            self.problems.push("Z6 an MSDU was lost");
        }
    }

    /// The poll is not answered yet, by the queue of its highest category, which has a chain
    /// on the air: what waits in another waits with it.
    fn polled_elsewhere(&self, goes: &[u32]) -> bool {
        self.is == Is::Asleep(Open::Asked)
            && goes
                .iter()
                .all(|id| of_a(*id) || self.on_air(self.category(*id)).is_some())
            && goes
                .iter()
                .filter(|id| of_a(**id))
                .map(|id| self.category(*id))
                .max_by_key(|of| *of == WmmAccessCategory::Voice)
                .is_some_and(|of| self.on_air(of).is_some())
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{:?}|{:?}|{}|{}|{}",
            (
                self.offered,
                self.left.b,
                self.dropped,
                self.left.asks,
                self.owed
            ),
            (
                self.left.losses,
                self.left.sleeps,
                self.left.polls,
                self.left.drops
            ),
            self.is,
            self.slept_over,
            self.around.net.key(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(bounds: Bounds, path: &[Move]) -> Visit<Move, Fact> {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        super::lists::transmissions(engine, 2);
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        around.net.pace = Pace::Later;
        let mut world = World {
            engine,
            around,
            left: bounds,
            dropped: false,
            offered: 0,
            owed: false,
            replied: false,
            is: Is::Awake,
            slept_over: None,
            read: 0,
            reached: Vec::new(),
            problems: Vec::new(),
        };
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        Visit {
            moves: world.moves(),
            key: world.key(),
            problems: core::mem::take(&mut world.problems),
            reached: core::mem::take(&mut world.reached),
        }
    })
}

/// However a client sleeps, polls, wakes and leaves beside another, and whenever the network
/// answers, it is sent what it asked for and nothing else, and nobody waits for it.
fn beside_another(bounds: Bounds, reach: Reach) {
    let must = [
        Fact::SleptOverALaidFrame,
        Fact::SleptOverAGrant,
        Fact::MissedAsItSlept,
        Fact::PastASleeper,
        Fact::PolledAsItWent,
        Fact::AnsweredByALateNetwork,
        Fact::AnsweredByAnother,
        Fact::WentAgain,
        Fact::WokeAsItWent,
        Fact::WokeToWhatWaited,
        Fact::LeftAsItWent,
    ];
    let of = |path: &[Move]| replay(bounds, path);
    search("a client's sleep beside another", 60_000, &must, reach, of);
}

/// The short run has every order of the first 8 moves.
#[test]
fn search_every_order_of_a_clients_sleep_beside_another() {
    beside_another(BESIDE, Reach::Moves(8));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_a_clients_sleep_beside_another_at_the_wide_bounds() {
    beside_another(BESIDE_WIDE, Reach::Whole);
}

/// The same over two access categories, of a network that may drop what it said waits.
fn over_two_categories(bounds: Bounds, reach: Reach) {
    let must = [
        Fact::SleptOverALaidFrame,
        Fact::SleptOverAGrant,
        Fact::AnsweredByALateNetwork,
        Fact::AnsweredByAnother,
        Fact::AnsweredByNothing,
        Fact::WentAgain,
        Fact::WokeAsItWent,
        Fact::LeftAsItWent,
    ];
    let of = |path: &[Move]| replay(bounds, path);
    search(
        "a client's sleep over two categories",
        60_000,
        &must,
        reach,
        of,
    );
}

/// The short run has every order of the first 8 moves.
#[test]
fn search_every_order_of_a_clients_sleep_over_two_categories() {
    over_two_categories(ALONE, Reach::Moves(8));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_a_clients_sleep_over_two_categories_at_the_wide_bounds() {
    over_two_categories(ALONE_WIDE, Reach::Whole);
}

/// The same of a client that asks for a receive agreement, awake or asleep: the reply is kept for it
/// as its data is, and a poll brings the one or the other.
fn a_reply(bounds: Bounds, reach: Reach) {
    let must = [
        Fact::MissedAsItSlept,
        Fact::AnsweredByTheReply,
        Fact::AnsweredBehindTheReply,
        Fact::AnsweredByAnother,
        Fact::WentAgain,
        Fact::WokeAsItWent,
        Fact::WokeToWhatWaited,
        Fact::LeftAsItWent,
    ];
    let of = |path: &[Move]| replay(bounds, path);
    search("a reply to a client that sleeps", 150_000, &must, reach, of);
}

/// The short run has every order of the first 8 moves.
#[test]
fn search_every_order_of_a_reply_to_a_client_that_sleeps() {
    a_reply(ANSWERED, Reach::Moves(8));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_a_reply_to_a_client_that_sleeps_at_the_wide_bounds() {
    a_reply(ANSWERED_WIDE, Reach::Whole);
}
