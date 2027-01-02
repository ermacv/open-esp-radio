//! Every order of the controller's commands, of what the two machines answer and of a run that ends by
//! itself, up to six commands. What the radio does is kept here apart from the keeper:
//!
//! - `K1`: each ticket is in one place and comes home once, the run's behind its run and in front of
//!   the end of what ended it;
//! - `K2`: an end says what the radio does: it runs behind "started" and an answered move, and is
//!   stopped behind the run's end, "halted" and "released";
//! - `K3`: whatever came, the machines' answers alone bring home the ticket of what is asked, and the
//!   run's one too once the run is over.

extern crate std;

use std::boxed::Box;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::format;
use std::vec::Vec;

use super::*;
use crate::mover::Window;
use crate::{Aim, LiveAsleep, RetuneCause, StartFailure};
use core::marker::PhantomData;
use oer_protocols_ieee80211_contracts_lower_mac::TransmitGate;
use oer_protocols_ieee80211_contracts_lower_mac::life::forge;

const ASKS: &str = "asks";
const RUNS: &str = "runs";

type Command = RadioCommand<&'static str, u8>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Act {
    Run,
    Move,
    Sleep,
    Halt,
    Release,
    /// The data's level looks into its lane once.
    Take,
    /// What is out comes to its end as asked.
    Goes,
    /// It fails, or the move does not begin.
    Fails,
    Stays,
    /// The port needs a stop.
    Over,
}

/// What the keeper asked and has no end of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Out {
    Nothing,
    Start,
    Move,
    /// A move that closes RF.
    Sleep,
    Halt,
    Release,
}

#[derive(Debug)]
struct World {
    keeper: &'static mut Keeper<'static, u8, &'static str>,
    down: VecDeque<(&'static str, RadioWord<&'static str, u8>)>,
    up: Vec<(&'static str, RadioEndWord)>,
    /// The tickets with the controller.
    asks: bool,
    runs: bool,
    out: Out,
    /// Whether the radio runs, and whether its run was ended by itself.
    running: bool,
    over: bool,
    released: bool,
    commands: u8,
    problems: Vec<&'static str>,
}

const fn stands() -> Stands<'static, u8> {
    Stands {
        permit: LiveRuns { brand: PhantomData },
        on: 1,
    }
}

const fn stopped() -> Permit<'static> {
    Permit::Live(Live::Stopped(LiveStopped { brand: PhantomData }))
}

fn order() -> Move<u8> {
    let window = Window {
        not_before: Instant::from_micros(1),
        not_after: Instant::from_micros(2),
    };
    Move::Home { to: 6, window }
}

const fn sleep() -> Move<u8> {
    let (not_before, back) = (Instant::from_micros(0), Instant::from_micros(9));
    let window = Window {
        not_before,
        not_after: not_before,
    };
    Move::Sleep { window, back }
}

impl World {
    fn new() -> Self {
        let place = Box::leak(Box::new(MaybeUninit::uninit()));
        Self {
            keeper: Keeper::place(place, LiveStopped { brand: PhantomData }),
            down: VecDeque::new(),
            up: Vec::new(),
            asks: true,
            runs: true,
            out: Out::Nothing,
            running: false,
            over: false,
            released: false,
            commands: 0,
            problems: Vec::new(),
        }
    }

    fn acts(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.asks && self.commands < 6 && !self.released {
            if self.runs {
                acts.push(Act::Run);
            }
            acts.extend([Act::Move, Act::Sleep, Act::Halt, Act::Release]);
        }
        if !self.down.is_empty() {
            acts.push(Act::Take);
        }
        match self.out {
            Out::Nothing => {}
            Out::Start => acts.extend([Act::Goes, Act::Fails]),
            Out::Move | Out::Sleep => acts.extend([Act::Goes, Act::Fails, Act::Stays]),
            Out::Halt | Out::Release => acts.push(Act::Goes),
        }
        if self.running && !self.over && matches!(self.out, Out::Nothing | Out::Move | Out::Sleep) {
            acts.push(Act::Over);
        }
        acts
    }

    fn send(&mut self, command: Command) {
        self.commands += 1;
        self.asks = false;
        if let RadioCommand::Run { .. } = &command {
            self.runs = false;
        }
        self.down.push_back(command.part());
    }

    fn act(&mut self, act: Act) {
        let mut up = Vec::new();
        let does = match act {
            Act::Run => {
                let (asks, runs) = (ASKS, RUNS);
                self.send(RadioCommand::Run { asks, runs, on: 1 });
                return;
            }
            Act::Move => return self.send(RadioCommand::Move(ASKS, order())),
            Act::Sleep => return self.send(RadioCommand::Move(ASKS, sleep())),
            Act::Halt => return self.send(RadioCommand::Halt(ASKS)),
            Act::Release => return self.send(RadioCommand::Release(ASKS, Network::Stays)),
            Act::Take => {
                let down = &mut self.down;
                let taken = self.keeper.take(|| down.pop_front(), &mut |ticket, word| {
                    up.push((ticket, word))
                });
                match taken {
                    Some(does) => does,
                    None => return,
                }
            }
            Act::Over => {
                self.over = true;
                self.step(Input::Interrupted, &mut up)
            }
            Act::Goes | Act::Fails | Act::Stays => {
                let input = self.ends(act);
                self.step(input, &mut up)
            }
        };
        self.does(does, &mut up);
        for (ticket, word) in up {
            self.came_up(ticket, word);
        }
    }

    fn step(
        &mut self,
        input: Input<'static, u8>,
        up: &mut Vec<(&'static str, RadioEndWord)>,
    ) -> Does<'static, u8> {
        self.keeper
            .step(input, &mut |ticket, word| up.push((ticket, word)))
    }

    /// The end of what is out.
    fn ends(&mut self, act: Act) -> Input<'static, u8> {
        let request = |end, permit| Input::Ended(Ended::Request(end, permit));
        match mem::replace(&mut self.out, Out::Nothing) {
            Out::Start if act == Act::Goes => {
                (self.running, self.over) = (true, false);
                request(Ok(End::Started), running(stands().permit))
            }
            Out::Start => {
                let why = Unreached::StartFailed(StartFailure::Channel);
                request(Err(why), stopped())
            }
            out @ (Out::Move | Out::Sleep) => Input::Moved(match act {
                Act::Goes if out == Out::Sleep => MoveEnd::Slept {
                    open: Instant::from_micros(9),
                    stands: stands(),
                },
                Act::Goes => MoveEnd::Moved {
                    next_beacon: None,
                    stands: stands(),
                },
                Act::Stays => MoveEnd::NotBegun(NotBegun::Late, stands()),
                _ => {
                    self.running = false;
                    MoveEnd::Failed(Unreached::RetuneFailed(RetuneCause::Channel), stopped())
                }
            }),
            Out::Halt => {
                self.running = false;
                request(Ok(End::Halted), stopped())
            }
            Out::Release => {
                (self.running, self.released) = (false, true);
                let (key, stopped, right) = forge();
                let retired = key.retire(stopped, key.units_home());
                let rooms = TransmitGate::forge().rooms_home(retired);
                Input::Ended(Ended::Released(key.release(rooms, right)))
            }
            Out::Nothing => unreachable!("something is out"),
        }
    }

    fn does(&mut self, does: Does<'static, u8>, up: &mut Vec<(&'static str, RadioEndWord)>) {
        match does {
            Does::Nothing | Does::Released(_) => {}
            Does::Ask(Request { aim, .. }) => {
                if self.out != Out::Nothing {
                    self.problems.push("K1 two requests are out");
                }
                self.out = match aim {
                    Aim::Run(_) => Out::Start,
                    Aim::Halt => Out::Halt,
                    Aim::Release(_) => Out::Release,
                    Aim::Retune(_) | Aim::Close | Aim::Wake => {
                        unreachable!("a move's is the mover's")
                    }
                };
            }
            Does::Walk(mover::Input::Order(Move::Sleep { .. }, _)) => self.out = Out::Sleep,
            Does::Walk(mover::Input::Order(..)) => self.out = Out::Move,
            // The mover gives the permit back at once.
            Does::Walk(mover::Input::GiveUp) => {
                // A sleep is given up asleep, and a halt is asked by that permit too.
                let live = match mem::replace(&mut self.out, Out::Nothing) {
                    Out::Sleep => Live::Asleep(LiveAsleep { brand: PhantomData }),
                    _ => Live::Running(stands().permit),
                };
                let end = MoveEnd::GivenUp(live);
                let does = self.step(Input::Moved(end), up);
                self.does(does, up);
            }
            Does::Walk(_) | Does::TokensEnded(_) => unreachable!("the keeper asks neither here"),
        }
    }

    fn came_up(&mut self, ticket: &'static str, word: RadioEndWord) {
        let mut wrong = |is: bool, what| {
            if is {
                self.problems.push(what);
            }
        };
        let home = match word {
            RadioEndWord::RunOver => {
                wrong(ticket != RUNS, "K1 the run's end brings another ticket");
                wrong(self.running, "K2 a run is over that goes on");
                &mut self.runs
            }
            RadioEndWord::Answer(answer) => {
                wrong(ticket != ASKS, "K1 an answer brings another ticket");
                let runs = match answer {
                    RadioAnswer::Started
                    | RadioAnswer::Moved { .. }
                    | RadioAnswer::Slept { .. }
                    | RadioAnswer::NotMoved(NotMoved::Stays(_)) => true,
                    RadioAnswer::NotStarted(_)
                    | RadioAnswer::NotMoved(NotMoved::NoRun | NotMoved::Failed(_))
                    | RadioAnswer::Halted
                    | RadioAnswer::Released => false,
                };
                wrong(runs != self.running, "K2 an answer says another radio");
                wrong(!runs && !self.runs, "K1 the run's end came behind");
                &mut self.asks
            }
        };
        if *home {
            self.problems.push("K1 a ticket came home twice");
        }
        *home = true;
        self.up.push((ticket, word));
    }

    /// Whether the machines' answers bring the tickets home.
    fn goes_through(&mut self) -> bool {
        for _ in 0..12 {
            if self.out != Out::Nothing {
                self.act(Act::Goes);
            } else if !self.down.is_empty() {
                self.act(Act::Take);
            } else {
                break;
            }
        }
        self.asks && self.runs != self.running
    }
}

fn walk(path: &[Act]) -> World {
    let mut world = World::new();
    for act in path {
        world.act(*act);
    }
    world
}

#[test]
fn search_every_order_of_what_comes_to_the_radios_end() {
    let mut seen = HashSet::new();
    let mut open = VecDeque::from([Vec::new()]);
    let mut wrong: BTreeMap<&str, Vec<Act>> = BTreeMap::new();
    let mut reached = HashSet::new();
    while let Some(path) = open.pop_front() {
        let mut world = walk(&path);
        reached.extend(world.up.drain(..).map(|(_, word)| format!("{word:?}")));
        let key = format!("{world:?}");
        if seen.insert(key) {
            assert!(seen.len() < 20_000, "the search passed its ceiling");
            for act in world.acts() {
                let mut next = path.clone();
                next.push(act);
                open.push_back(next);
            }
        }
        if !world.goes_through() {
            world.problems.push("K3 a ticket does not come home");
        }
        for problem in &world.problems {
            wrong.entry(problem).or_insert_with(|| path.clone());
        }
    }
    std::println!("search of the radio's end: {} states", seen.len());
    assert!(wrong.is_empty(), "{wrong:#?}");
    for must in [
        "RunOver",
        "Started",
        "NotStarted",
        "Moved",
        "Late",
        "NoRun",
        "RetuneFailed",
        "Failed(Interrupted)",
        "Halted",
        "Released",
    ] {
        assert!(
            reached.iter().any(|word| word.contains(must)),
            "nothing reached: {must}"
        );
    }
}

/// A second run while one stands ends both, as a halt does: the radio is stopped with both tickets at home, and the
/// next run is a run.
#[test]
fn a_second_run_ends_the_one_that_stands() {
    let mut world = walk(&[Act::Run, Act::Take, Act::Goes]);
    let mut up = Vec::new();
    let second = RadioWord::Run {
        runs: "second",
        on: 6,
    };
    let does = world
        .keeper
        .take(|| Some((ASKS, second)), &mut |ticket, word| {
            up.push((ticket, word))
        });
    assert!(matches!(does, Some(Does::Ask(Request { .. }))));
    assert_eq!(up, [("second", RadioEndWord::RunOver)]);
    up.clear();
    let halted = Input::Ended(Ended::Request(Ok(End::Halted), stopped()));
    let does = world.step(halted, &mut up);
    assert!(matches!(does, Does::Nothing));
    let refused = RadioAnswer::NotStarted(Unreached::Interrupted);
    let ends = [
        (RUNS, RadioEndWord::RunOver),
        (ASKS, RadioEndWord::Answer(refused)),
    ];
    assert_eq!(up, ends);
    (world.asks, world.runs, world.running) = (true, true, false);
    for act in [Act::Run, Act::Take, Act::Goes] {
        world.act(act);
    }
    assert!(matches!(world.keeper.at, At::Rest(AtRest::Runs(..))));
    assert!(world.problems.is_empty(), "{:?}", world.problems);
}
