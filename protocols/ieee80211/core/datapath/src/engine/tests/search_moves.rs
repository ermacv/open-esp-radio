//! Every order of an access point's switches beside the moves of its radio: orders that take the
//! place of the last, target times, absences of a station, moves with the first announcement and
//! with the second, and data that waits.
//!
//! What may go is kept here apart from the engine:
//!
//! - `M1`: nothing of the access point goes while the radio is elsewhere, nor from its switch on
//!   until the radio moved with it;
//! - `M2`: the radio leaves with a BSS by its last announcement alone, and without one for the
//!   station alone; refused, it changes nothing;
//! - `M3`: on its channel its beacon goes at each target time, and data that waits goes at once;
//! - `M4`: an arrival names the next target time of a BSS that is on its channel, and none else.

use super::beacons::{INTERVAL, begins, on, orders, settle, start};
use super::moves::away;
use super::search_both::{Reach, Visit, search};
use super::sleep::{Beside, Two};
use super::*;
use oer_protocols_ieee80211_testing_model::BeaconQueue;
use std::string::String;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    /// A switch, two target times ahead.
    Orders,
    /// The next target time.
    Time,
    Offers,
    /// The radio leaves for the station.
    Absence,
    /// With the BSS, by the announcement of this number.
    Goes(usize),
    /// For good, without a word of the BSS.
    Leaves,
    /// The gate opens where the radio left for.
    Arrives,
    /// It opens where it was: the radio did not leave.
    Stays,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// The switch began while the station was away.
    SwitchedInAnAbsence,
    /// The first of two announcements was refused.
    Stale,
    Moved,
    /// Data waited for the end of an absence, and went.
    WaitedForHome,
    WaitedForTheMove,
    /// A later order came while the radio moved by the one before it.
    OrderedMeanwhile,
}

/// Where the radio is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Is {
    Here,
    Away,
    /// Behind a shut gate, on the channel that it `was` on: it left for this, or for home.
    Shut(Was, Option<Leaves>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Was {
    Here,
    Away,
}

struct World<'w, 'id> {
    engine: &'w mut Two<'w, 'id>,
    around: Beside<'id>,
    time: u64,
    is: Is,
    /// Each switch that was announced, with its target time.
    announced: Vec<(Announced, u64)>,
    /// Whether the last of them was carried out.
    moved: bool,
    /// Whether the radio moved by an earlier one: the BSS is on neither channel.
    elsewhere: bool,
    offered: u32,
    /// When the data was offered.
    since: Option<u64>,
    absences: u8,
    /// What is left of its times, and how often the radio may yet stay.
    left: Bounds,
    read: usize,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

/// How far a search goes.
#[derive(Clone, Copy)]
struct Bounds {
    times: u64,
    /// How often the radio stays behind a gate that was shut.
    stays: u8,
}

const BOUNDS: Bounds = Bounds { times: 2, stays: 0 };
/// The same where the radio may stay, and a target time more.
const WIDE: Bounds = Bounds { times: 4, stays: 1 };

impl World<'_, '_> {
    /// The target time of the switch that is announced and not carried out.
    fn switch(&self) -> Option<u64> {
        self.announced
            .last()
            .map(|(_, at)| *at)
            .filter(|_| !self.moved)
    }

    /// Whether the BSS has left its channel by its word.
    fn left(&self) -> bool {
        self.switch().is_some_and(|at| at <= self.time)
    }

    fn goes(&self) -> bool {
        self.is == Is::Here && !self.left() && !self.elsewhere
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.announced.len() < 2 && !self.moved {
            moves.push(Move::Orders);
        }
        if self.time < self.left.times {
            moves.push(Move::Time);
        }
        if self.offered == 0 {
            moves.push(Move::Offers);
        }
        match self.is {
            Is::Here => {
                if self.absences > 0 {
                    moves.push(Move::Absence);
                }
                moves.push(Move::Leaves);
                moves.extend((0..self.announced.len()).map(Move::Goes));
            }
            Is::Away => moves.push(Move::Absence),
            Is::Shut(was, _) => {
                moves.push(Move::Arrives);
                if was == Was::Here && self.left.stays > 0 {
                    moves.push(Move::Stays);
                }
            }
        }
        moves
    }

    /// The radio is to leave so: whether it does.
    fn leaves(&mut self, leaves: Leaves) -> bool {
        let left = away(&mut *self.engine, &mut self.around, &leaves).is_ok();
        settle(&mut *self.engine, &mut self.around);
        let shut = matches!(self.engine.gate_now(), EngineGate::Shut(_));
        if left != shut {
            self.problems.push("M2 a refused leaving shut the gate");
        }
        left
    }

    fn arrives(&mut self, arrival: Arrival) {
        let live = self.around.live.take().expect("the radio runs");
        let EngineGate::Shut(shut) = self.engine.gate_now() else {
            unreachable!("the gate is shut");
        };
        let turn = self.around.turn();
        let (arrived, _) = shut.arrives(&arrival, &live, turn.port, turn.now);
        let _ = self.engine.round(&mut self.around.turn());
        self.around.live = Some(live);
        let next = self
            .goes()
            .then(|| Instant::from_micros((self.time + 1) * INTERVAL));
        if arrived.next_beacon != next {
            self.problems
                .push("M4 an arrival names another target time");
        }
    }

    fn apply(&mut self, action: Move) {
        let went = self.goes();
        let waited = !self.around.net.offered().is_empty();
        match action {
            Move::Orders => {
                let at = self.time + 2;
                let switches = orders(&mut *self.engine, &mut self.around, at * INTERVAL);
                match (switches, self.left() || self.elsewhere) {
                    (Switches::At(announced), false) if begins(switches) == Some(at * INTERVAL) => {
                        self.announced.push((announced, at));
                    }
                    (Switches::TooLate, true) => {}
                    _ => self.problems.push("a switch is announced wrongly"),
                }
            }
            Move::Time => {
                self.time += 1;
                self.around.micros = self.time * INTERVAL + 10;
                let _ = self.engine.due(&mut self.around.turn());
                if self.is == Is::Away && self.switch() == Some(self.time) {
                    self.reached.push(Fact::SwitchedInAnAbsence);
                }
            }
            Move::Offers => {
                self.offered += 1;
                self.since = Some(self.time);
                self.around
                    .net
                    .offer(self.offered, WmmUserPriority::UP0, CLIENT_A);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Absence => {
                let was = match self.is {
                    Is::Away => Was::Away,
                    Is::Here | Is::Shut(..) => {
                        self.absences -= 1;
                        Was::Here
                    }
                };
                if !self.leaves(Leaves::Station) {
                    self.problems.push("M2 the station may always leave");
                }
                let whom = (was == Was::Here).then_some(Leaves::Station);
                self.is = Is::Shut(was, whom);
            }
            Move::Leaves => {
                if self.leaves(Leaves::Home) {
                    self.problems.push("M2 a BSS is left without its word");
                }
            }
            Move::Goes(number) => {
                let leaves = Leaves::Bss(self.announced[number].0);
                let last = number + 1 == self.announced.len() && !self.moved && !self.elsewhere;
                if self.leaves(leaves) != last {
                    self.problems.push("M2 a BSS moves by another announcement");
                }
                if last {
                    self.is = Is::Shut(Was::Here, Some(leaves));
                }
                if number + 1 != self.announced.len() {
                    self.reached.push(Fact::Stale);
                }
            }
            Move::Arrives => {
                let Is::Shut(_, whom) = self.is else {
                    unreachable!("the gate is shut");
                };
                self.is = match whom {
                    Some(Leaves::Station) => Is::Away,
                    Some(gone) => {
                        let last = self.announced.last().map(|(last, _)| Leaves::Bss(*last));
                        if last == Some(gone) {
                            self.moved = true;
                            self.reached.push(Fact::Moved);
                        } else {
                            self.elsewhere = true;
                            self.reached.push(Fact::OrderedMeanwhile);
                        }
                        Is::Here
                    }
                    None => Is::Here,
                };
                if waited && self.goes() {
                    self.reached.push(match whom {
                        None => Fact::WaitedForHome,
                        Some(_) => Fact::WaitedForTheMove,
                    });
                }
                self.arrives(whom.map_or(Arrival::Home, Arrival::There));
            }
            Move::Stays => {
                self.left.stays -= 1;
                self.is = Is::Here;
                self.arrives(Arrival::Stayed);
            }
        }
        settle(&mut *self.engine, &mut self.around);
        self.check(action, went);
    }

    fn check(&mut self, action: Move, went: bool) {
        let published = &self.around.port.published()[self.read..];
        let beacons = published
            .iter()
            .filter(|went| went.frames[0][0] == 0x80)
            .count();
        // What was laid before the gate began to close may be settled in the step that shuts it.
        if !published.is_empty() && !self.goes() && !went {
            self.problems
                .push("M1 something goes of an access point that rests");
        }
        if self.goes() {
            // One that was written behind the shut gate goes yet, when the radio did not leave.
            let late = action == Move::Stays && beacons <= 1;
            if !late && (beacons == 1) != (action == Move::Time) {
                self.problems
                    .push("M3 a beacon goes at each target time and at no other");
            }
            if !self.around.net.offered().is_empty() {
                self.problems.push("M3 data waits on its channel");
            }
        }
        self.read = self.around.port.published().len();
        // Its time runs on while it waits: some two intervals.
        let old = self.since.is_some_and(|since| self.time >= since + 2);
        if !self.around.seen.0.is_empty() && !old {
            self.problems.push("data was lost");
        }
    }

    fn key(&self) -> String {
        std::format!(
            "{:?}|{}|{}",
            (
                self.time,
                self.is,
                self.announced.iter().map(|(_, at)| *at).collect::<Vec<_>>(),
                (self.moved, self.elsewhere),
                (self.offered, self.since),
                (self.absences, self.left.stays)
            ),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(bounds: Bounds, path: &[Move]) -> Visit<Move, Fact> {
    let mut visit = None;
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let read = around.port.published().len();
        let mut world = World {
            engine,
            around,
            time: 0,
            is: Is::Here,
            announced: Vec::new(),
            moved: false,
            elsewhere: false,
            offered: 0,
            since: None,
            absences: 1,
            left: bounds,
            read,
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
    visit.expect("the path was walked")
}

fn beside_the_moves(bounds: Bounds, reach: Reach) {
    let must = [
        Fact::SwitchedInAnAbsence,
        Fact::Stale,
        Fact::Moved,
        Fact::WaitedForHome,
        Fact::WaitedForTheMove,
        Fact::OrderedMeanwhile,
    ];
    let of = |path: &[Move]| replay(bounds, path);
    search(
        "a switch beside the radio's moves",
        60_000,
        &must,
        reach,
        of,
    );
}

/// The short run has every order of the first 7 moves.
#[test]
fn search_every_order_of_a_switch_beside_the_radios_moves() {
    beside_the_moves(BOUNDS, Reach::Moves(7));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_a_switch_beside_the_radios_moves_at_the_wide_bounds() {
    beside_the_moves(WIDE, Reach::Whole);
}
