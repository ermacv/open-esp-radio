//! Every order of what may come to a move: time, the air that ends, the retune's end, a word that it
//! end, somebody else's hand on the gate, and turns that nothing asked for. What the radio does is
//! kept here apart from the machine:
//!
//! - `W1`: the radio is retuned under a gate that shut for the move, to the channel of the order or
//!   home, and is begun within the order's window and before its `back`;
//! - `W2`: the permit is always in one place, and each order ends once and gives it back;
//! - `W3`: an end says where the radio stands, and `Moved` and what never left leave the gate open;
//! - `W4`: whatever came, time and the port's answers alone end the move: it rests on nothing that
//!   does not come.
//!
//! A move of a BSS is the runtime's to test, whose engine makes the announcement.

extern crate std;

use std::boxed::Box;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::string::String;
use std::vec::Vec;
use std::{format, println};

use super::*;
use crate::{Aim, RetuneCause};
use oer_protocols_ieee80211_contracts_lower_mac::{GateNow, TransmitGate};

const HOME: u8 = 1;
const THERE: u8 = 6;
const LAST: u64 = 7;

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

const WINDOW: Window = Window {
    not_before: at(1),
    not_after: at(2),
};

/// What is ordered, by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Absence,
    /// Its time may be over before the gate is shut.
    ShortAbsence,
    Home,
    /// The engine does not let the radio go.
    Refused,
}

impl Kind {
    fn order(self) -> Move<u8> {
        let absence = |back| Move::Station {
            to: THERE,
            window: WINDOW,
            back: at(back),
        };
        match self {
            Self::Absence => absence(5),
            Self::ShortAbsence => absence(2),
            Self::Home | Self::Refused => Move::Home {
                to: THERE,
                window: WINDOW,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Act {
    Order(Kind),
    Time,
    Turn,
    /// The air is quiet: a closing gate is shut.
    Quiet,
    Tuned,
    /// The retune fails, or the port needs a stop.
    Fails,
    Back,
    GiveUp,
    /// Somebody else closes the gate.
    Closes,
    /// The port needs a stop: the machine lends no proof from then on.
    Over,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Open,
    Closing,
    Shut,
}

/// Where the permit is.
#[derive(Debug)]
enum Holds<'id> {
    Controller(LiveRuns<'id>),
    Mover,
    /// The retune to this channel.
    Port(LiveRuns<'id>, u8),
    /// The radio stopped.
    Stopped,
}

struct World<'id> {
    mover: &'id mut Mover<'id, u8>,
    now: u64,
    gate: Gate,
    channel: u8,
    holds: Holds<'id>,
    kind: Kind,
    /// Since when the gate closes for this move.
    began: Option<u64>,
    orders: u8,
    words: u8,
    closes: u8,
    ends: u8,
    /// The instant it rests until, when it names one.
    until: Option<Instant>,
    away: bool,
    /// Whether the run goes on.
    runs: bool,
    reached: Vec<&'static str>,
    problems: Vec<&'static str>,
}

fn permit<'id>() -> LiveRuns<'id> {
    LiveRuns {
        brand: core::marker::PhantomData,
    }
}

impl<'id> World<'id> {
    fn new() -> Self {
        Self {
            mover: Mover::place(Box::leak(Box::new(MaybeUninit::uninit()))),
            now: 0,
            gate: Gate::Open,
            channel: HOME,
            holds: Holds::Controller(permit()),
            kind: Kind::Home,
            began: None,
            orders: 2,
            words: 2,
            closes: 1,
            ends: 0,
            until: None,
            away: false,
            runs: true,
            reached: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn acts(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.now < LAST {
            acts.push(Act::Time);
        }
        if self.gate == Gate::Closing {
            acts.push(Act::Quiet);
        }
        if self.gate == Gate::Open && self.closes > 0 {
            acts.push(Act::Closes);
        }
        match &self.holds {
            Holds::Controller(_) if self.orders > 0 && self.gate == Gate::Open && self.runs => {
                let kinds = [Kind::Absence, Kind::ShortAbsence, Kind::Home, Kind::Refused];
                acts.extend(kinds.map(Act::Order));
            }
            Holds::Controller(_) | Holds::Stopped => {}
            Holds::Port(..) => acts.extend([Act::Tuned, Act::Fails]),
            Holds::Mover => {}
        }
        if let Holds::Mover | Holds::Port(..) = &self.holds {
            acts.push(Act::Turn);
            if self.runs {
                acts.push(Act::Over);
            }
            if self.words > 0 {
                acts.extend([Act::Back, Act::GiveUp]);
            }
        }
        acts
    }

    fn act(&mut self, act: Act) {
        let input = match act {
            Act::Time => {
                self.now += 1;
                return;
            }
            Act::Quiet => {
                self.gate = Gate::Shut;
                self.engine_moved();
                return;
            }
            Act::Closes => {
                self.closes -= 1;
                self.gate = Gate::Closing;
                self.engine_moved();
                return;
            }
            Act::Order(kind) => {
                let Holds::Controller(permit) = mem::replace(&mut self.holds, Holds::Mover) else {
                    unreachable!("the controller has the permit");
                };
                self.orders -= 1;
                (self.kind, self.began, self.away) = (kind, None, false);
                let on = self.channel;
                Input::Order(kind.order(), Stands { permit, on })
            }
            Act::Over => {
                self.runs = false;
                return;
            }
            Act::Turn => Input::Turn,
            Act::Back => {
                self.words -= 1;
                Input::Back
            }
            Act::GiveUp => {
                self.words -= 1;
                Input::GiveUp
            }
            Act::Tuned | Act::Fails => {
                let Holds::Port(permit, to) = mem::replace(&mut self.holds, Holds::Mover) else {
                    unreachable!("a retune is under way");
                };
                if act == Act::Tuned {
                    self.channel = to;
                    Input::Ended(Ok(End::Started), Permit::Live(Live::Running(permit)))
                } else {
                    let why = Unreached::RetuneFailed(RetuneCause::Channel);
                    let brand = core::marker::PhantomData;
                    let stopped = Live::Stopped(crate::LiveStopped { brand });
                    Input::Ended(Err(why), Permit::Live(stopped))
                }
            }
        };
        self.step(input);
    }

    /// Behind each pass over the data a move under way has its turn.
    fn engine_moved(&mut self) {
        if let Holds::Mover = &self.holds {
            self.step(Input::Turn);
        }
    }

    fn step(&mut self, input: Input<'id, u8>) {
        let now = at(self.now);
        let mut forged = TransmitGate::forge();
        let GateNow::Shut(shut) = forged.now() else {
            unreachable!("a new gate is shut");
        };
        let rests = {
            let mut step = self.mover.step(input, now);
            loop {
                step = match step {
                    Step::Shut(ask) => match self.gate {
                        Gate::Open => {
                            let refused = self.kind == Kind::Refused;
                            if !refused {
                                self.gate = Gate::Closing;
                                self.began = self.began.or(Some(self.now));
                            }
                            ask.open(if refused {
                                Err(Stays::Unannounced)
                            } else {
                                Ok(())
                            })
                        }
                        Gate::Closing => ask.closing(),
                        Gate::Shut => ask.shut(&shut),
                    },
                    Step::Open(ask) => {
                        if self.gate != Gate::Shut {
                            self.problems.push("W1 a gate is to open that is not shut");
                        }
                        let runs = self.runs;
                        if runs {
                            self.gate = Gate::Open;
                        }
                        ask.shut(|_, _| {
                            runs.then_some(Arrived {
                                stay: Stay::FIRST,
                                next_beacon: None,
                            })
                        })
                    }
                    Step::Rests(rests) => break rests,
                };
            }
        };
        self.rests(rests);
    }

    fn rests(&mut self, rests: Rests<'id, u8>) {
        self.until = None;
        match rests {
            Rests::Until(until) => self.until = until,
            Rests::Retune(request) => {
                let Request { aim, brand, .. } = request;
                let Aim::Retune(to) = aim else {
                    unreachable!("it asks retunes alone");
                };
                if self.gate != Gate::Shut {
                    self.problems
                        .push("W1 a retune under a gate that is not shut");
                }
                let back = match self.kind.order() {
                    Move::Station { back, .. } => Some(back),
                    Move::Home { .. } | Move::Bss(_) => None,
                };
                let begun = self.began.is_some_and(|began| (1..=2).contains(&began));
                let over = back.is_some_and(|back| back <= at(self.now));
                match (self.channel, to) {
                    (HOME, THERE) if begun && !over => {}
                    (HOME, THERE) => self.problems.push("W1 it left out of its time"),
                    (THERE, HOME) if back.is_some() => {}
                    _ => self.problems.push("W1 a retune to nowhere"),
                }
                self.holds = Holds::Port(LiveRuns { brand }, to);
            }
            Rests::Away { back, .. } => {
                self.reached.push("away");
                self.away = true;
                if self.channel != THERE || self.gate != Gate::Open {
                    self.problems.push("W3 it is away where it is not");
                }
                self.until = Some(back);
            }
            Rests::Others(..) => self.problems.push("W2 its own request was another's"),
            Rests::Ended(end) => self.ended(end),
        }
    }

    fn ended(&mut self, end: MoveEnd<'id, u8>) {
        self.ends += 1;
        let stands = match end {
            MoveEnd::NotBegun(why, stands) => {
                self.reached.push(match why {
                    NotBegun::Late => "late",
                    NotBegun::GivenUp => "given up before",
                    NotBegun::Stays(_) => "refused",
                });
                if self.began.is_some() && self.gate != Gate::Open {
                    self.problems.push("W3 it stayed behind its own shut gate");
                }
                stands
            }
            MoveEnd::Moved { stands, .. } => {
                if !self.runs {
                    self.problems.push("W5 it moved in a run that is over");
                }
                let home = matches!(self.kind.order(), Move::Station { .. });
                self.reached.push(match (home, self.away) {
                    (true, true) => "home again",
                    (true, false) => "home without a stay",
                    (false, _) => "moved",
                });
                if self.gate != Gate::Open || self.channel != if home { HOME } else { THERE } {
                    self.problems.push("W3 it moved elsewhere");
                }
                stands
            }
            MoveEnd::GivenUp(permit) => {
                self.reached.push("given up");
                if !self.runs && self.gate == Gate::Shut {
                    self.reached.push("shut over an ended run");
                }
                Stands {
                    permit,
                    on: self.channel,
                }
            }
            MoveEnd::Failed(..) => {
                self.reached.push("failed");
                self.holds = Holds::Stopped;
                return;
            }
        };
        if stands.on != self.channel {
            self.problems.push("W3 an end says another channel");
        }
        self.holds = Holds::Controller(stands.permit);
        // What the search orders next goes from the first channel.
        if self.channel != HOME {
            self.orders = 0;
        }
    }

    /// Whether time and the port end what is under way.
    fn goes_through(&mut self) -> bool {
        for _ in 0..40 {
            match &self.holds {
                Holds::Controller(_) | Holds::Stopped => return true,
                Holds::Port(..) => self.act(Act::Tuned),
                Holds::Mover if self.gate == Gate::Closing => self.act(Act::Quiet),
                Holds::Mover => match self.until {
                    Some(until) => {
                        self.now = self.now.max(until.as_micros());
                        self.act(Act::Turn);
                    }
                    None => return false,
                },
            }
        }
        false
    }

    fn key(&self) -> String {
        format!(
            "{:?}|{:?}",
            self.mover,
            (
                (self.now, self.gate, self.channel, &self.holds),
                (self.kind, self.began, self.away, self.runs),
                (self.orders, self.words, self.closes, self.until),
            )
        )
    }
}

fn walk(path: &[Act]) -> World<'static> {
    let mut world = World::new();
    for act in path {
        world.problems.clear();
        world.reached.clear();
        let ends = world.ends;
        world.act(*act);
        if world.ends > ends + 1 {
            world.problems.push("W2 a move ended twice");
        }
    }
    world
}

#[test]
fn search_every_order_of_what_comes_to_a_move() {
    let mut seen = HashSet::new();
    let mut open = VecDeque::from([Vec::new()]);
    let mut wrong: BTreeMap<&str, Vec<Act>> = BTreeMap::new();
    let mut reached = HashSet::new();
    let mut ways = 0;
    while let Some(path) = open.pop_front() {
        let world = walk(&path);
        ways += 1;
        for problem in &world.problems {
            wrong.entry(problem).or_insert_with(|| path.clone());
        }
        reached.extend(world.reached.iter().copied());
        if !seen.insert(world.key()) {
            continue;
        }
        assert!(
            seen.len() < 60_000,
            "the search passed its ceiling: {wrong:?}"
        );
        for act in world.acts() {
            let mut next = path.clone();
            next.push(act);
            open.push_back(next);
        }
        let mut world = world;
        world.problems.clear();
        if !world.goes_through() {
            wrong.entry("W4 it hangs").or_insert_with(|| path.clone());
        }
        for problem in &world.problems {
            wrong.entry(problem).or_insert_with(|| path.clone());
        }
    }
    println!("search of a move: {} states, {ways} ways", seen.len());
    assert!(wrong.is_empty(), "{wrong:#?}");
    for must in [
        "away",
        "home again",
        "home without a stay",
        "moved",
        "late",
        "refused",
        "given up before",
        "given up",
        "shut over an ended run",
        "failed",
    ] {
        assert!(reached.contains(must), "nothing reached: {must}");
    }
}

/// The end of a request that the move did not make is the controller's.
#[test]
fn another_requests_end_goes_on_to_the_controller() {
    let world = World::new();
    let permit = Permit::Live(Live::Running(permit()));
    let step = world
        .mover
        .step(Input::Ended(Ok(End::Started), permit), at(0));
    assert!(matches!(
        step,
        Step::Rests(Rests::Others(
            Ok(End::Started),
            Permit::Live(Live::Running(_))
        ))
    ));
}
