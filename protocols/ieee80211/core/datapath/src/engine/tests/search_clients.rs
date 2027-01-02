//! Every order of an access point's commands beside its two clients: frames to each, a farewell, the
//! question to one that sleeps and polls, its link's end and the interface's stop, with chains that
//! end or miss and time that runs out.
//!
//! - `C1`: each command ends once, and its end is told by the pump's next look at the latest once
//!   nothing it waits for is left;
//! - `C2`: nothing waits beside a free queue: what is owed to a client that hears it is on the air;
//! - `C3`: the stop is told behind every other end, of an interface that has nothing left;
//! - `C4`: a chain goes under the key whose number its frames have
//!   ([`sealed_well`](oer_protocols_ieee80211_testing_model::Counts::sealed_well));
//! - `C6`: a watch ends with its link, and says nothing before;
//! - `C5`: a poll brings one frame at most, never the request for an agreement, and none of it goes to a client that sleeps but by a
//!   poll or by its controller's order.

use super::clients_commanded::{A, B, WHETHER, asks, frame, order, tell, tickets};
use super::commanded::ask;
use super::search_both::{Reach, Visit, search};
use super::sleep::{Beside, Two, polls, says};
use super::*;
use crate::own::GIVEN_FRAMES;
use oer_protocols_ieee80211_core_upper_mac::block_ack::OwedDelba;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::Priorities;
use oer_protocols_ieee80211_wire::status::ReasonCode;

const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
/// The sleeps, the polls and the wakings of client A.
const SAYS: u8 = 2;
/// When a command is given, and when what does not wait long is over.
const NOW: u64 = 1_000;
const LATE: u64 = 2_000;

/// What a world may still do.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    frames: u8,
    losses: u8,
    question: Question,
}

/// What a frame is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    /// To client A, under its key.
    Sealed,
    /// To client A, its link's end behind it.
    Farewell,
    /// To client B.
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    Gives(Kind),
    Asks,
    Sleeps,
    Wakes,
    Polls,
    /// The chain on the air ends, delivered or missed.
    Ends(bool),
    Unlinks,
    Stops,
    /// The network closes: nothing waits for a client that sleeps any more.
    Closes,
    /// The time of the questions and of the frames to A is over.
    Late,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// A question waited for a client that sleeps, and a poll brought it.
    AskedByAPoll,
    /// One waited, and the waking brought it.
    AskedByTheWaking,
    /// One ended by its time, by its link's end.
    AskedNever,
    /// A frame waited for a client that sleeps, and a poll brought it.
    GivenByAPoll,
    /// One waited, and went as the network closed.
    GivenByTheClosing,
    /// Frames to both clients lay beside each other.
    SideBySide,
    /// A frame ended without the link that it needed.
    WithoutALink,
    /// The stop waited for a frame.
    StoppedBehindAFrame,
}

const MUST: [Fact; 8] = [
    Fact::GivenByAPoll,
    Fact::GivenByTheClosing,
    Fact::AskedByAPoll,
    Fact::AskedByTheWaking,
    Fact::AskedNever,
    Fact::SideBySide,
    Fact::WithoutALink,
    Fact::StoppedBehindAFrame,
];

/// How the interface's stop stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stop {
    Not,
    Asked,
    Told,
}

struct World<'w, 'id> {
    question: Question,
    /// Its TIDs are watched, beside a question about them.
    watched: bool,
    engine: &'w mut Two<'w, 'id>,
    around: Beside<'id>,
    frames: u8,
    losses: u8,
    questions: u8,
    says: u8,
    late: bool,
    asleep: bool,
    /// A polled, and the question that answers it has not ended.
    polled: bool,
    /// The places whose frames have not ended, and whom each is for.
    given: [Option<Kind>; GIVEN_FRAMES],
    asked: bool,
    unlinking: bool,
    stop: Stop,
    closed: bool,
    published: usize,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl World<'_, '_> {
    fn linked(&mut self) -> bool {
        let mut data = ap_flowing(&mut *self.engine);
        matches!(data.client(Client::new(0).unwrap()), PeerPlace::Linked(_))
    }

    fn on_air(&self) -> bool {
        self.around.port.air(TxContender::Category(VOICE)) != HardwareIs::Free
    }

    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.on_air() {
            moves.push(Move::Ends(true));
            if self.losses > 0 {
                moves.push(Move::Ends(false));
            }
        }
        if !self.closed && self.stop != Stop::Told {
            moves.push(Move::Closes);
        }
        if self.stop != Stop::Not {
            // What waits for a client that sleeps holds the stop back until then.
            if !self.late && self.kept() {
                moves.push(Move::Late);
            }
            return moves;
        }
        if self.frames > 0 && self.given.contains(&None) {
            // A controller gives no frame to a client behind its farewell.
            if !self.given.contains(&Some(Kind::Farewell)) && !self.unlinking {
                moves.extend([Move::Gives(Kind::Sealed), Move::Gives(Kind::Farewell)]);
            }
            moves.push(Move::Gives(Kind::Other));
        }
        if self.questions > 0 && !self.asked {
            moves.push(Move::Asks);
        }
        if self.says > 0 && self.linked() {
            moves.push(if self.asleep {
                Move::Wakes
            } else {
                Move::Sleeps
            });
            if self.asleep {
                moves.push(Move::Polls);
            }
        }
        if !self.unlinking && self.linked() && !self.given.contains(&Some(Kind::Farewell)) {
            moves.push(Move::Unlinks);
        }
        if !self.late {
            moves.push(Move::Late);
        }
        moves.push(Move::Stops);
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = if self.late { LATE } else { NOW };
        let waited = self.waits();
        let kept = self.kept();
        match action {
            Move::Gives(kind) => self.gives(kind),
            Move::Asks => {
                self.questions -= 1;
                self.asked = true;
                asks(
                    &mut *self.engine,
                    &mut self.around,
                    (A, self.question),
                    LATE,
                );
            }
            Move::Sleeps | Move::Wakes => {
                self.says -= 1;
                self.asleep = action == Move::Sleeps;
                let power = match action {
                    Move::Sleeps => StaPowerManagement::PowerSave,
                    _ => StaPowerManagement::Active,
                };
                let _ = says(&mut *self.engine, &mut self.around, CLIENT_A, power);
            }
            Move::Polls => {
                self.says -= 1;
                self.polled = self.asked;
                polls(&mut *self.engine, &mut self.around);
            }
            Move::Ends(delivered) => {
                self.losses -= u8::from(!delivered);
                let air = if delivered { Air::Ack } else { Air::NoAck };
                self.around.port.set_air(VOICE, air);
                let _ = self.engine.transmitted(&mut self.around.turn());
                self.around.port.set_air(VOICE, Air::Hold);
            }
            Move::Unlinks => {
                self.unlinking = true;
                tell(&mut *self.engine, &mut self.around, A, ClientWord::Unlink);
            }
            Move::Stops => {
                self.stop = Stop::Asked;
                if self.given.iter().any(Option::is_some) {
                    self.reached.push(Fact::StoppedBehindAFrame);
                }
                let stop = BssCommand::Stop(tickets().stop);
                let _ = self.engine.bss(stop, &mut self.around.turn());
            }
            Move::Closes => {
                self.closed = true;
                let closes = BssCommand::Closes(tickets().closes);
                let _ = self.engine.bss(closes, &mut self.around.turn());
            }
            Move::Late => {
                self.late = true;
                self.around.micros = LATE;
                let _ = self.engine.due(&mut self.around.turn());
            }
        }
        for _ in 0..8 {
            let follows = self.engine.clients_follow(&mut self.around.turn());
            if self.engine.round(&mut self.around.turn()).and(follows) == Rest::Event {
                break;
            }
        }
        if waited && self.went_a_question() {
            match action {
                Move::Polls => self.reached.push(Fact::AskedByAPoll),
                Move::Wakes => self.reached.push(Fact::AskedByTheWaking),
                _ => {}
            }
        }
        if kept && self.went_a_given() {
            match action {
                Move::Polls => self.reached.push(Fact::GivenByAPoll),
                Move::Closes => self.reached.push(Fact::GivenByTheClosing),
                _ => {}
            }
        }
        self.reads();
        self.check();
    }

    fn gives(&mut self, kind: Kind) {
        self.frames -= 1;
        let at = self.given.iter().position(Option::is_none).unwrap();
        self.given[at] = Some(kind);
        let both = [Kind::Sealed, Kind::Other];
        if both.iter().all(|kind| self.given.contains(&Some(*kind))) {
            self.reached.push(Fact::SideBySide);
        }
        let (to, sealed) = match kind {
            Kind::Sealed | Kind::Farewell => (A, FrameProtection::Protected),
            Kind::Other => (B, FrameProtection::Unprotected),
        };
        let order = order(FrameClass::Management, sealed);
        let order = FrameOrder {
            until: match kind {
                Kind::Sealed | Kind::Farewell => Instant::from_micros(LATE),
                Kind::Other => order.until,
            },
            ..order
        };
        let given = frame(&mut self.around, order, 1);
        let given = match kind {
            Kind::Farewell => given.then(Then::Unlink),
            Kind::Sealed | Kind::Other => given,
        };
        let ticket = tickets().frames.into_iter().nth(at).unwrap();
        let command = BssCommand::Frame(ticket, FrameTo::Client(to), given);
        let _ = self.engine.bss(command, &mut self.around.turn());
    }

    /// Whether a frame for A is kept while that one sleeps.
    fn kept(&mut self) -> bool {
        let of_a = [Some(Kind::Sealed), Some(Kind::Farewell)];
        self.asleep
            && !self.closed
            && !self.late
            && self.linked()
            && self.given.iter().any(|given| of_a.contains(given))
    }

    fn went_a_given(&self) -> bool {
        let went = self.around.port.published().iter().skip(self.published);
        went.flat_map(|went| &went.frames)
            .any(|mpdu| mpdu[0] == 0xc0)
    }

    /// Whether a question waits for A, which sleeps.
    fn waits(&mut self) -> bool {
        self.asked && self.asleep && self.linked()
    }

    fn went_a_question(&self) -> bool {
        let went = self.around.port.published().iter().skip(self.published);
        went.flat_map(|went| &went.frames)
            .any(|mpdu| mpdu[0] == 0xd0)
    }

    /// The pump reads what ended.
    fn reads(&mut self) {
        while let Some(end) = self.engine.client_ended() {
            assert!(matches!(end.word, ClientEndWord::Unlinked));
            if !core::mem::take(&mut self.unlinking) {
                self.problems.push("C1 a link's end was told twice");
            }
            self.asleep = false;
        }
        while let Some(end) = self.engine.query_ended() {
            self.polled = false;
            if !core::mem::take(&mut self.asked) {
                self.problems.push("C1 a question ended twice");
            }
            if let FrameEnd::NotSent(_) = end.end {
                self.reached.push(Fact::AskedNever);
            }
        }
        while let Some(end) = self.engine.watch_ended() {
            let over = end.what == Watched::Over && !self.linked();
            if !core::mem::take(&mut self.watched) || !over {
                self.problems
                    .push("C6 a watch ended without its link's end");
            }
        }
        while let Some(end) = self.engine.bss_ended(&mut self.around.port) {
            match end.part().1 {
                BssEndWord::Frame(at, end, block, _) => {
                    self.around.port.block_unused(block);
                    if self.given[at.get()].take().is_none() {
                        self.problems.push("C1 a frame ended twice");
                    }
                    if end == FrameEnd::NotSent(Unsent::NoLink) {
                        self.reached.push(Fact::WithoutALink);
                    }
                }
                BssEndWord::Stopped(_) => {
                    let state = self.around.port.state().access_point;
                    let keys = state.pairwise.iter().any(Option::is_some);
                    let under_way = self.asked
                        || self.watched
                        || self.unlinking
                        || self.given.iter().any(Option::is_some)
                        || self.stop != Stop::Asked;
                    if under_way || keys || self.on_air() {
                        self.problems
                            .push("C3 a stop was told before the rest ended");
                    }
                    self.stop = Stop::Told;
                }
                BssEndWord::Closes if self.closed => {}
                BssEndWord::Started(..)
                | BssEndWord::Protected(_)
                | BssEndWord::Switches(_)
                | BssEndWord::Closes
                | BssEndWord::GroupKeyed(..) => {
                    self.problems.push("C1 nobody asked for it");
                }
            }
        }
        if !self.linked() {
            self.asleep = false;
            if self.watched {
                self.problems.push("C6 a watch outlives its link");
            }
        }
    }

    fn check(&mut self) {
        if !self.around.port.counts().sealed_well() {
            self.problems.push("C4 a chain is not sealed by its key");
        }
        let went = self.around.port.published().len() - self.published;
        let to_a = self.around.port.published()[self.published..]
            .iter()
            .filter(|went| went.frames[0][0] == 0xd0)
            .count();
        let polled = self.polled && !matches!(self.question, Question::Agreement(_));
        if self.asleep && to_a > 0 && !polled && self.asked {
            self.problems
                .push("C5 a question went to a client that sleeps");
        }
        if went > 1 {
            self.problems.push("C5 two frames went at once");
        }
        self.published = self.around.port.published().len();
        // What nothing holds back is on the air or has ended.
        let kept = self.kept();
        let given = self
            .given
            .iter()
            .any(|given| given.is_some() && (!kept || *given == Some(Kind::Other)));
        let question = self.asked && !self.asleep;
        let leaves = self.unlinking || (self.stop == Stop::Asked && !kept);
        if !self.on_air() && (given || question || leaves) {
            self.problems
                .push("C2 a command waits, and nobody has a step that ends it");
        }
        if self.late && self.asked && !self.on_air() {
            self.problems.push("C1 a question outlived its time");
        }
        if self.stop == Stop::Told && self.around.port.buffers_free().get() != MODEL_TX_BUFFERS {
            self.problems.push("C3 a buffer is not home");
        }
    }

    fn key(&mut self) -> std::string::String {
        let counts = (self.frames, self.losses, self.questions, self.says);
        std::format!(
            "{counts:?} {:?} {:?} {:?}|{}|{}|{}",
            (
                self.late,
                self.asleep,
                self.polled,
                self.asked,
                self.unlinking,
                self.watched,
                self.closed
            ),
            self.given,
            self.stop,
            self.engine.key(),
            self.engine.parts.2.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(bounds: Bounds, path: &[Move]) -> Visit<Move, Fact> {
    let mut visit = None;
    super::client_keys::on_keyed_clients(|engine, mut around| {
        around.port.set_air(VOICE, Air::Hold);
        // B's link is open: its frames need no key.
        let published = around.port.published().len();
        let watched = !matches!(bounds.question, Question::Association(_));
        if watched {
            engine.watch(WatchCommand {
                client: A,
                ticket: (),
                word: WatchWord {
                    of: Priorities::EMPTY.with(WmmUserPriority::UP0),
                },
            });
        }
        let mut world = World {
            question: bounds.question,
            watched,
            engine,
            around,
            frames: bounds.frames,
            losses: bounds.losses,
            questions: 1,
            says: SAYS,
            late: false,
            asleep: false,
            polled: false,
            given: [None; GIVEN_FRAMES],
            asked: false,
            unlinking: false,
            stop: Stop::Not,
            closed: false,
            published,
            reached: Vec::new(),
            problems: Vec::new(),
        };
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        visit = Some(Visit {
            moves: world.moves(),
            key: world.key(),
            problems: core::mem::take(&mut world.problems),
            reached: core::mem::take(&mut world.reached),
        });
    });
    visit.expect("the world ran")
}

/// Whatever an access point commands, and however its clients answer, each command ends once and
/// none waits for a step that nobody has: over an air that loses nothing.
fn an_access_points_commands_as_far_as(reach: Reach) {
    let bounds = Bounds {
        frames: 2,
        losses: 0,
        question: WHETHER,
    };
    let replay = |path: &[Move]| replay(bounds, path);
    search("an access point's commands", 60_000, &MUST, reach, replay);
}

/// The short run has every order of the first 6 moves.
#[test]
fn search_every_order_of_an_access_points_commands() {
    an_access_points_commands_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_an_access_points_commands_whole() {
    an_access_points_commands_as_far_as(Reach::Whole);
}

/// The same of one frame beside the question, where the air loses one.
fn an_access_points_commands_over_a_loss_as_far_as(reach: Reach) {
    let bounds = Bounds {
        frames: 1,
        losses: 1,
        question: WHETHER,
    };
    let must = MUST.into_iter();
    let must: Vec<Fact> = must.filter(|fact| *fact != Fact::SideBySide).collect();
    let replay = |path: &[Move]| replay(bounds, path);
    search(
        "an access point's commands over a loss",
        60_000,
        &must,
        reach,
        replay,
    );
}

/// The short run has every order of the first 6 moves.
#[test]
fn search_every_order_of_an_access_points_commands_over_a_loss() {
    an_access_points_commands_over_a_loss_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_an_access_points_commands_over_a_loss_whole() {
    an_access_points_commands_over_a_loss_as_far_as(Reach::Whole);
}

/// The same of the questions about an agreement, whose TIDs are watched meanwhile: a request for one, which no
/// poll brings, and the DELBA that ends one.
fn the_questions_about_an_agreement_as_far_as(reach: Reach) {
    let request = Question::Agreement(ask(WmmUserPriority::UP0));
    let ends = Question::Ends(OwedDelba {
        tid: WmmUserPriority::UP0,
        reason: ReasonCode::TIMEOUT,
    });
    for (question, polls_bring) in [(request, false), (ends, true)] {
        let bounds = Bounds {
            frames: 1,
            losses: 1,
            question,
        };
        let must = MUST.into_iter().filter(|fact| match fact {
            Fact::SideBySide => false,
            Fact::AskedByAPoll => polls_bring,
            _ => true,
        });
        let must: Vec<Fact> = must.collect();
        let replay = |path: &[Move]| replay(bounds, path);
        search(
            "the questions about an agreement",
            60_000,
            &must,
            reach,
            replay,
        );
    }
}

/// The short run has every order of the first 5 moves.
#[test]
fn search_every_order_of_the_questions_about_an_agreement() {
    the_questions_about_an_agreement_as_far_as(Reach::Moves(5));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_the_questions_about_an_agreement_whole() {
    the_questions_about_an_agreement_as_far_as(Reach::Whole);
}
