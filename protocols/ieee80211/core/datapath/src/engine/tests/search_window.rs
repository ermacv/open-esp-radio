//! Every order of the group's window beside a station on the same radio, over a network that
//! answers a grant later. Client A sleeps from the start.
//!
//! - `W1`: in the window no frame of a client begins before the group's have gone (IEEE Std
//!   802.11-2020, 11.2.3.4 and 11.2.3.6, f));
//! - `W2`: nor one of the station's in the group's category, where a frame of the group lies;
//! - `W3`: in the window the station goes else: what it has waits beside no free queue, though the group's next
//!   frame or a client's is out with the network;
//! - `W4`: nobody waits for nothing with no answer outstanding.

use super::both::{
    BothEngine, Layout, TO_ALL, beacon_went, both, group_before_a_sleeper, offer_of, went,
};
use super::search_both::{Reach, Visit, search};
use super::*;

/// The one instant of the world: no MSDU ends by its age, and when it was laid is history.
const NOW: u64 = 1_000;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
const CATEGORIES: [WmmAccessCategory; 2] = [BEST_EFFORT, VOICE];
const GROUP: u32 = 21;
const FRAMES: u32 = 2;

/// An MSDU of the station or of client B, by its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Offer(u32, WmmUserPriority);

const OFFERS: [Offer; 3] = [
    Offer(1, WmmUserPriority::UP0),
    Offer(2, WmmUserPriority::UP6),
    Offer(12, WmmUserPriority::UP6),
];

const fn of_station(id: u32) -> bool {
    id < 10
}

fn category(id: u32) -> WmmAccessCategory {
    let known = OFFERS.iter().find(|offer| offer.0 == id);
    known.map_or(BEST_EFFORT, |offer| offer.1.access_category())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    OffersTheGroup,
    Offers(usize),
    Answers,
    Ends(WmmAccessCategory),
    Beacon,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// The station's best effort waited for a frame of the group.
    TheStationWaited,
    /// It went as the network had not written the group's next.
    TheStationWentInTheGap,
    /// The station's voice went in the window, past a client's that waits.
    VoicePastAClient,
    AClientWentBehind,
}

struct World<'w, 'id> {
    engine: &'w mut BothEngine<'w, 'id>,
    around: Around<'id, Layout>,
    group: u32,
    offered: [bool; 3],
    beacon: bool,
    /// The window is open: a beacon announced frames, and none said yet that no more follows.
    open: bool,
    read: usize,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl World<'_, '_> {
    fn on_air(&self, of: WmmAccessCategory) -> Option<u32> {
        if self.around.port.air(TxContender::Category(of)) == HardwareIs::Free {
            return None;
        }
        let went = went(&self.around);
        went.into_iter().rev().find(|id| category(*id) == of)
    }

    /// The MSDUs laid in the port and not on the air.
    fn laid(&self) -> Vec<u32> {
        let mut laid = laid(&self.around);
        laid.retain(|id| CATEGORIES.iter().all(|of| self.on_air(*of) != Some(*id)));
        laid
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.group < FRAMES {
            moves.push(Move::OffersTheGroup);
        }
        let left = (0..OFFERS.len()).filter(|at| !self.offered[*at]);
        moves.extend(left.map(Move::Offers));
        if !self.around.net.held.is_empty() {
            moves.push(Move::Answers);
        }
        let ends = CATEGORIES
            .into_iter()
            .filter(|of| self.on_air(*of).is_some());
        moves.extend(ends.map(Move::Ends));
        if !self.beacon && self.group > 0 {
            moves.push(Move::Beacon);
        }
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = NOW;
        match action {
            Move::OffersTheGroup => {
                let id = GROUP + self.group;
                self.group += 1;
                let to = (TO_ALL, WmmUserPriority::UP0);
                offer_of(self.engine, &mut self.around, to, id..id + 1);
            }
            Move::Offers(at) => {
                self.offered[at] = true;
                let Offer(id, priority) = OFFERS[at];
                let to = if of_station(id) {
                    ACCESS_POINT_ADDRESS
                } else {
                    CLIENT_B
                };
                offer_of(self.engine, &mut self.around, (to, priority), id..id + 1);
            }
            Move::Answers => {
                self.around.net.answer_oldest();
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Ends(of) => {
                self.around.port.set_air(of, Air::Ack);
                let _ = self.engine.transmitted(&mut self.around.turn());
                self.around.port.set_air(of, Air::Hold);
            }
            Move::Beacon => {
                self.beacon = true;
                // One that has nothing to announce opens nothing.
                let group = |id: &u32| *id >= GROUP;
                self.open =
                    self.around.net.offered().iter().any(group) || self.laid().iter().any(group);
                beacon_went(self.engine, &mut self.around);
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
        let laid = self.laid();
        let mut waits = laid.clone();
        waits.extend(self.around.net.offered());
        let group_waits = waits.iter().any(|id| *id >= GROUP);
        let group_lies = laid.iter().any(|id| *id >= GROUP);
        let frames: Vec<(u32, bool)> = self.around.port.published()[self.read..]
            .iter()
            .map(|went| {
                let frame = &went.frames[0];
                (named(frame).unwrap(), frame[1] & 0x20 != 0)
            })
            .collect();
        self.read = self.around.port.published().len();
        for (id, more) in frames {
            if id >= GROUP {
                self.open &= more;
            } else if of_station(id) {
                if self.open && category(id) == BEST_EFFORT {
                    match (group_lies, group_waits) {
                        (true, _) => {
                            self.problems
                                .push("W2 the station went before a frame of the group");
                        }
                        (false, true) => self.reached.push(Fact::TheStationWentInTheGap),
                        (false, false) => {}
                    }
                }
                if self.open && category(id) == VOICE && waits.contains(&12) {
                    self.reached.push(Fact::VoicePastAClient);
                }
            } else {
                if self.open && group_waits {
                    self.problems
                        .push("W1 a client's frame went before the group's");
                }
                if self.beacon {
                    self.reached.push(Fact::AClientWentBehind);
                }
            }
        }
        if self.open && group_lies && waits.contains(&1) {
            self.reached.push(Fact::TheStationWaited);
        }
        let held = &self.around.net.held;
        let of_the_station = held.iter().any(|grant| grant.peer().to_u8() == 0);
        let free = |id: &&u32| self.on_air(category(**id)).is_none();
        let station_waits = waits
            .iter()
            .filter(|id| of_station(**id))
            .filter(free)
            .any(|id| category(*id) != BEST_EFFORT || !group_lies);
        let group_on_air = self.on_air(BEST_EFFORT).is_some_and(|id| id >= GROUP);
        let behind = self.open && group_waits || self.beacon && group_on_air;
        let others = waits.iter().filter(free).any(|id| {
            if *id >= GROUP {
                self.open
            } else {
                of_station(*id) || !behind
            }
        });
        let settled = held.is_empty();
        // Before and after it a client that is lent a buffer has its turn, as ever.
        if self.open && station_waits && !of_the_station {
            self.problems
                .push("W3 the station waits beside a free queue");
        }
        if others && settled {
            self.problems
                .push("W4 what may go waits beside a free queue");
        }
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{}|{}|{}",
            (self.group, self.offered, self.beacon, self.open),
            self.around.net.key(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(path: &[Move]) -> Visit<Move, Fact> {
    running::<Layout, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let (engine, mut around, _) = both(run, &mut slot);
        around.port.set_air(VOICE, Air::Hold);
        group_before_a_sleeper(engine, &mut around);
        around.net.pace = Pace::Later;
        let mut world = World {
            engine,
            around,
            group: 0,
            offered: [false; 3],
            beacon: false,
            open: false,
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

/// Whenever the beacon goes and the network answers, the group goes before our clients, and the
/// station gives it its own category alone, frame by frame.
fn the_window_beside_a_station_as_far_as(reach: Reach) {
    let must = [
        Fact::TheStationWaited,
        Fact::TheStationWentInTheGap,
        Fact::VoicePastAClient,
        Fact::AClientWentBehind,
    ];
    search("the window beside a station", 60_000, &must, reach, replay);
}

/// The short run has every order of the first 8 moves.
#[test]
fn search_every_order_of_the_window_beside_a_station() {
    the_window_beside_a_station_as_far_as(Reach::Moves(8));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_the_window_beside_a_station_whole() {
    the_window_beside_a_station_as_far_as(Reach::Whole);
}
