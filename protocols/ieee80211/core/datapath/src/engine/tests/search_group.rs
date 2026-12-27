//! Every order of an access point's group beside its clients, over a network that answers a grant
//! later: frames to the group and to a client that listens, chains that end, DTIM
//! beacons at any moment, and a client that sleeps, wakes, polls and leaves.
//!
//! What may go is kept here apart from the engine, by the words of IEEE Std 802.11-2024, 11.2.3.6,
//! f) and g), and 11.2.3.7, e):
//!
//! - `G1`: while a client sleeps a frame to the group goes behind a DTIM beacon alone, and none
//!   behind one that said that no more follows: the sleeper listens no longer (11.2.3.7, e));
//! - `G2`: each goes once, in the order they came, under a packet number above the last, which is
//!   the one a client that joins is told;
//! - `G3`: behind the beacon no frame of a client begins before the group's have gone;
//! - `G4`: a frame says that more follows when more waits, and only behind a beacon;
//! - `G5`: what a beacon would say of the group is what is there;
//! - `G6`: nothing that may go waits beside a free queue with no answer outstanding.

use super::group::{ALL, beacon, beacon_of_a_short_window, install, link, offer, traffic};
use super::receive::{meta, uplink};
use super::search_both::{Reach, Visit, search};
use super::sleep::{Beside, Two, ends, polls, says};
use super::*;
use oer_protocols_ieee80211_wire::beacon::GroupTraffic;

/// The one instant of the world: no MSDU ends by its age, and when it was laid is history.
const NOW: u64 = 1_000;
/// The frames to the group are named from here on, and the clients' below.
const GROUP: u32 = 21;
/// The MSDU of the client that sleeps, and those of the other.
const A: (u32, WmmUserPriority) = (1, WmmUserPriority::UP0);
const B: u32 = 11;
/// The Null that answers a poll of client A which finds nothing, of voice.
const NULL: u32 = 2;
const CATEGORIES: [WmmAccessCategory; 2] = [BEST_EFFORT, WmmAccessCategory::Voice];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    OffersTheGroup,
    OffersA,
    OffersB,
    Answers,
    /// The chain of the category ends, delivered.
    Ends(WmmAccessCategory),
    /// The frame to the group on the air is ended before the air.
    Denied,
    /// A DTIM beacon was sent, and said of the group what the engine told.
    Beacon,
    Sleeps,
    Wakes,
    Polls,
    Leaves,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    WaitedForASleeper,
    WentBehindABeacon,
    /// A client's frame waited for the group's.
    AClientWaited,
    /// The next DTIM beacon came before all had gone.
    ABeaconInTheWindow,
    /// A frame came behind the beacon, and goes in its window.
    CameInTheWindow,
    /// A frame came as the one on the air had said that no more follows it.
    CameBehindTheLast,
    /// The window ended by its count, with a frame waiting.
    EndedByItsCount,
    /// The last frame of a window never reached the air, and went in it again.
    TheLastWentAgain,
    /// The window opened over a frame that the network had not written yet.
    OpenedOverAGrant,
    /// The client fell asleep with a frame to the group on the air.
    SleptUnderAGroupFrame,
    WokeToWhatWaited,
    LeftAndLetTheGroupGo,
    /// The client polled in the window, and was answered behind it.
    PolledInTheWindow,
    /// A poll of it found nothing.
    AnsweredByANull,
}

/// How far a search goes.
#[derive(Clone, Copy)]
struct Bounds {
    /// The frames to the group.
    group: u32,
    /// Whether client A has an MSDU, and the priority of client B's.
    a: bool,
    b: WmmUserPriority,
    polls: u8,
    beacons: u8,
    /// Frames to the group that the port ends before the air.
    denials: u8,
    /// The frames to the group that a window takes.
    window: u32,
}

/// A stream to the group and beacons, beside a client's voice.
const STREAM: Bounds = Bounds {
    denials: 0,
    window: GROUP_WINDOW as u32,
    group: 3,
    a: false,
    b: WmmUserPriority::UP6,
    polls: 0,
    beacons: 2,
};

/// The same with a frame that is ended before the air.
const STREAM_WIDE: Bounds = Bounds {
    denials: 1,
    ..STREAM
};

/// The same with a window that is shorter than the stream.
const SHALLOW: Bounds = Bounds {
    window: 2,
    ..STREAM
};

/// A sleeper with an MSDU of its own, in one category with the other client and the group.
const POLLS: Bounds = Bounds {
    denials: 0,
    window: GROUP_WINDOW as u32,
    group: 1,
    a: true,
    b: WmmUserPriority::UP0,
    polls: 1,
    beacons: 1,
};
/// The same with a second frame to the group.
const POLLS_WIDE: Bounds = Bounds { group: 2, ..POLLS };

/// How client A is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Is {
    Awake,
    Asleep,
    Gone,
}

struct World<'w, 'id> {
    engine: &'w mut Two<'w, 'id>,
    around: Beside<'id>,
    /// What is left to happen, and the priority of client B's MSDU.
    left: Bounds,
    /// What was offered: of the group, of A and of B.
    offered: (u32, bool, bool),
    slept: bool,
    is: Is,
    /// A poll was made and may be answered.
    polled: bool,
    /// A DTIM beacon announced frames, and none has gone yet that said that no more follows.
    open: bool,
    /// The last frame to the group that was published said so.
    last: bool,
    /// The frames that went in the window, whose bound is the window.
    in_window: u32,
    read: usize,
    /// The next frame to the group, and the last packet number of one.
    next: u32,
    number: u8,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

/// Which of them `frame` is.
fn name(frame: &[u8]) -> Option<u32> {
    if frame[0] == 0xc8 {
        Some(NULL)
    } else {
        named(frame)
    }
}

fn of_group(id: u32) -> bool {
    id >= GROUP
}

impl World<'_, '_> {
    const fn category(&self, id: u32) -> WmmAccessCategory {
        if id == B {
            self.left.b.access_category()
        } else if id == NULL {
            WmmAccessCategory::Voice
        } else {
            BEST_EFFORT
        }
    }

    fn on_air(&self, of: WmmAccessCategory) -> Option<u32> {
        if self.around.port.air(TxContender::Category(of)) == HardwareIs::Free {
            return None;
        }
        let published = self.around.port.published().iter().rev();
        let mut ids = published.filter_map(|went| name(&went.frames[0]));
        ids.find(|id| self.category(*id) == of)
    }

    fn group_on_air(&self) -> bool {
        self.on_air(BEST_EFFORT).is_some_and(of_group)
    }

    /// The MSDUs that have not gone: laid and not on the air, or at the network.
    fn waits(&self) -> Vec<u32> {
        let mut waits = laid(&self.around);
        waits.retain(|id| CATEGORIES.iter().all(|of| self.on_air(*of) != Some(*id)));
        waits.extend(self.around.net.offered());
        waits
    }

    fn group_waits(&self) -> bool {
        self.waits().into_iter().any(of_group)
    }

    fn granted_the_group(&self) -> bool {
        let mut held = self.around.net.held.iter();
        held.any(|grant| grant.peer().to_u8() == 2)
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.offered.0 < self.left.group {
            moves.push(Move::OffersTheGroup);
        }
        if !self.offered.2 {
            moves.push(Move::OffersB);
        }
        if self.left.a && !self.offered.1 && self.is != Is::Gone {
            moves.push(Move::OffersA);
        }
        if !self.around.net.held.is_empty() {
            moves.push(Move::Answers);
        }
        for of in CATEGORIES {
            if self.on_air(of).is_some() {
                moves.push(Move::Ends(of));
            }
        }
        if self.left.denials > 0 && self.group_on_air() {
            moves.push(Move::Denied);
        }
        if self.left.beacons > 0 {
            moves.push(Move::Beacon);
        }
        match self.is {
            Is::Awake if !self.slept => moves.push(Move::Sleeps),
            Is::Asleep => {
                moves.extend([Move::Wakes, Move::Leaves]);
                if self.left.polls > 0 {
                    moves.push(Move::Polls);
                }
            }
            Is::Awake | Is::Gone => {}
        }
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = NOW;
        let waited = self.group_waits();
        match action {
            Move::OffersTheGroup => {
                let id = GROUP + self.offered.0;
                self.offered.0 += 1;
                offer(
                    self.engine,
                    &mut self.around,
                    (ALL, WmmUserPriority::UP0),
                    id..id + 1,
                );
                if self.open && self.group_on_air() {
                    self.reached.push(if self.last {
                        Fact::CameBehindTheLast
                    } else {
                        Fact::CameInTheWindow
                    });
                }
            }
            Move::OffersA => {
                self.offered.1 = true;
                offer(self.engine, &mut self.around, (CLIENT_A, A.1), A.0..A.0 + 1);
            }
            Move::OffersB => {
                let (id, tid) = (B, self.left.b);
                self.offered.2 = true;
                offer(self.engine, &mut self.around, (CLIENT_B, tid), id..id + 1);
            }
            Move::Answers => {
                self.around.net.answer_oldest();
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Ends(of) => {
                // The window ends with the frame that said that no more follows it.
                if self.on_air(of).is_some_and(of_group) && self.last {
                    self.open = false;
                }
                ends(self.engine, &mut self.around, of, Air::Ack);
            }
            Move::Denied => {
                self.left.denials -= 1;
                self.next -= 1;
                if self.open && self.last {
                    // Nobody heard it, nor that it was the last: the window has room for it
                    // yet, and for no other.
                    self.in_window = self.left.window - 1;
                    self.reached.push(Fact::TheLastWentAgain);
                }
                ends(self.engine, &mut self.around, BEST_EFFORT, Air::Deny);
            }
            Move::Beacon => {
                self.left.beacons -= 1;
                if traffic(self.engine, &self.around) != GroupTraffic::Nothing {
                    if self.open {
                        self.reached.push(Fact::ABeaconInTheWindow);
                    }
                    if self.granted_the_group() {
                        self.reached.push(Fact::OpenedOverAGrant);
                    }
                    // A frame on its way that said it is the last is the window's.
                    self.in_window = if self.group_on_air() && self.last {
                        self.left.window
                    } else {
                        0
                    };
                    self.open = true;
                    if self.left.window == 2 {
                        beacon_of_a_short_window(self.engine, &mut self.around);
                    } else {
                        beacon(self.engine, &mut self.around);
                    }
                }
            }
            Move::Sleeps => {
                self.slept = true;
                if self.group_on_air() {
                    self.reached.push(Fact::SleptUnderAGroupFrame);
                }
                self.is = Is::Asleep;
                self.around.port.land(&uplink(0x1108, CLIENT_A), meta());
                let _ = self.engine.received(&mut self.around.turn());
            }
            Move::Wakes => {
                self.is = Is::Awake;
                self.polled = false;
                if waited {
                    self.reached.push(Fact::WokeToWhatWaited);
                }
                let awake = StaPowerManagement::Active;
                let _ = says(self.engine, &mut self.around, CLIENT_A, awake);
            }
            Move::Polls => {
                self.left.polls -= 1;
                self.polled = true;
                if self.open && self.offered.1 {
                    self.reached.push(Fact::PolledInTheWindow);
                }
                polls(self.engine, &mut self.around);
            }
            Move::Leaves => {
                self.is = Is::Gone;
                let mut data = ap_flowing(&mut *self.engine);
                let PeerPlace::Linked(client) = data.client(Client::new(0).unwrap()) else {
                    panic!("client A is linked");
                };
                let _ = client.unlink(&mut self.around.turn());
                if waited && self.group_on_air() {
                    self.reached.push(Fact::LeftAndLetTheGroupGo);
                }
            }
        }
        while self.engine.round(&mut self.around.turn()) == Rest::Round {}
        self.check();
    }

    fn check(&mut self) {
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("a chain is not sealed by the key it names");
        }
        let waits = self.waits();
        let more_of_the_group = self.group_waits();
        let published: Vec<Vec<u8>> = self.around.port.published()[self.read..]
            .iter()
            .map(|went| went.frames[0].clone())
            .collect();
        for frame in &published {
            let (id, more) = (name(frame).unwrap(), frame[1] & 0x20 != 0);
            if !of_group(id) {
                if id == NULL {
                    self.reached.push(Fact::AnsweredByANull);
                }
                if self.open && more_of_the_group {
                    self.problems
                        .push("G3 a client's frame went before the group's");
                }
                continue;
            }
            if self.is == Is::Asleep && !self.open {
                self.problems
                    .push("G1 a frame to the group went as a client sleeps");
            }
            if self.open {
                self.reached.push(Fact::WentBehindABeacon);
            }
            if id != self.next || frame[24] <= self.number {
                self.problems.push("G2 it went twice, or out of its order");
            }
            (self.next, self.number, self.last) = (id + 1, frame[24], !more);
            self.in_window += u32::from(self.open);
            let fits = self.in_window < self.left.window;
            if self.open && more_of_the_group && !fits {
                self.reached.push(Fact::EndedByItsCount);
            }
            if more != (self.open && more_of_the_group && fits) {
                self.problems
                    .push("G4 it does not say whether more follows");
            }
        }
        self.read = self.around.port.published().len();
        if self.open && !more_of_the_group && !self.group_on_air() {
            self.open = false;
        }
        let told = self.engine.parts.1.last_number();
        if told.value() != u64::from(self.number) {
            self.problems
                .push("G2 a client that joins is told another number");
        }
        let expected = match (self.open, self.is, more_of_the_group) {
            (true, ..) => GroupTraffic::Going,
            (false, Is::Asleep, true) => GroupTraffic::Waits,
            _ => GroupTraffic::Nothing,
        };
        if traffic(self.engine, &self.around) != expected {
            self.problems
                .push("G5 the beacon would say another thing of the group");
        }
        if expected == GroupTraffic::Waits {
            self.reached.push(Fact::WaitedForASleeper);
        }
        let holds_back = self.open && (self.group_on_air() || more_of_the_group);
        let goes = |id: u32| {
            if of_group(id) {
                self.open || self.is != Is::Asleep
            } else if holds_back {
                false
            } else {
                id != A.0 || self.is == Is::Awake
            }
        };
        if holds_back && waits.contains(&B) {
            self.reached.push(Fact::AClientWaited);
        }
        let idle = |id: &u32| goes(*id) && self.on_air(self.category(*id)).is_none();
        if self.around.net.held.is_empty() && waits.iter().any(idle) {
            self.problems
                .push("G6 what may go waits beside a free queue");
        }
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{:?}|{:?}|{}|{}|{}",
            (self.offered, self.slept),
            (self.left.polls, self.left.beacons, self.left.denials),
            (self.is, self.open, self.last, self.in_window, self.polled),
            (self.next, self.number),
            self.around.net.key(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(bounds: Bounds, path: &[Move]) -> Visit<Move, Fact> {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 16);
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        around.net.pace = Pace::Later;
        link(engine, &mut around, CCMP);
        super::group::clients_keyed(engine, &mut around);
        install(engine, &mut around, 1);
        let mut world = World {
            engine,
            around,
            left: bounds,
            offered: (0, false, false),
            slept: false,
            is: Is::Awake,
            polled: false,
            open: false,
            last: false,
            in_window: 0,
            read: 0,
            next: GROUP,
            number: 0,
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

/// Whenever a beacon goes, a client sleeps or the network answers, the group is sent what waited
/// behind a DTIM beacon, before the clients, and nobody waits for nothing.
fn a_stream(bounds: Bounds, reach: Reach) {
    let must = [
        Fact::WaitedForASleeper,
        Fact::WentBehindABeacon,
        Fact::AClientWaited,
        Fact::ABeaconInTheWindow,
        Fact::CameInTheWindow,
        Fact::CameBehindTheLast,
        Fact::OpenedOverAGrant,
        Fact::SleptUnderAGroupFrame,
        Fact::WokeToWhatWaited,
        Fact::LeftAndLetTheGroupGo,
    ];
    let of = |path: &[Move]| replay(bounds, path);
    let denied: &[Fact] = match bounds.denials {
        0 => &[],
        _ => &[Fact::TheLastWentAgain],
    };
    let must = [&must[..], denied].concat();
    search("a stream to the group", 60_000, &must, reach, of);
}

/// The short run has every order of the first 8 moves.
#[test]
fn search_every_order_of_a_stream_to_the_group() {
    a_stream(STREAM, Reach::Moves(8));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_a_stream_to_the_group_at_the_wide_bounds() {
    a_stream(STREAM_WIDE, Reach::Whole);
}

/// The same with a window shorter than the stream: it ends by its count, and what is left goes
/// behind the next beacon.
fn a_stream_past_a_short_window_as_far_as(reach: Reach) {
    let must = [
        Fact::WaitedForASleeper,
        Fact::WentBehindABeacon,
        Fact::AClientWaited,
        Fact::ABeaconInTheWindow,
        Fact::EndedByItsCount,
        Fact::CameBehindTheLast,
    ];
    let of = |path: &[Move]| replay(SHALLOW, path);
    search("a stream past a short window", 60_000, &must, reach, of);
}

/// The short run has every order of the first 8 moves.
#[test]
fn search_every_order_of_a_stream_past_a_short_window() {
    a_stream_past_a_short_window_as_far_as(Reach::Moves(8));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_a_stream_past_a_short_window_whole() {
    a_stream_past_a_short_window_as_far_as(Reach::Whole);
}

/// The same beside a client that polls for an MSDU of its own.
fn beside_a_poll(bounds: Bounds, reach: Reach) {
    let must = [
        Fact::WaitedForASleeper,
        Fact::WentBehindABeacon,
        Fact::AClientWaited,
        Fact::PolledInTheWindow,
        Fact::AnsweredByANull,
    ];
    let of = |path: &[Move]| replay(bounds, path);
    search("the group beside a poll", 60_000, &must, reach, of);
}

/// The short run has every order of the first 7 moves.
#[test]
fn search_every_order_of_the_group_beside_a_poll() {
    beside_a_poll(POLLS, Reach::Moves(7));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_the_group_beside_a_poll_at_the_wide_bounds() {
    beside_a_poll(POLLS_WIDE, Reach::Whole);
}
