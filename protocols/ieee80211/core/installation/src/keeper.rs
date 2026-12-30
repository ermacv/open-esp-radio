//! The radio's end of the controller's lane: it holds the permit of the run, joins each command with
//! it, and says once of every run that it is over.
//!
//! The lane has two tickets ([`RadioTickets`]). One goes down with whatever is asked and comes back
//! with that one's end. The other goes down with a run, lies here as long as the run lasts, and comes
//! back as it is over, whoever ended it: the port, a halt, a move that failed, a start that was
//! refused. It goes up in front of the end of what ended the run, so who reads the lane in its order
//! knows of the one when it hears the other, and no end is of a run before.
//!
//! It is no machine's judge: what it orders is a request of the installation's machine or an order of
//! the [`Mover`](crate::mover::Mover), and what comes back of either goes on to the controller. It
//! takes a command in every state of the radio, also without a run, and ends it.
//!
//! **A run that ends in the middle of a move** finds the permit in the mover. The move is given up,
//! the halt is asked by the permit that its end brings, and both tickets go home as the radio is
//! stopped, not when the absence would have been over.

use core::mem::{self, MaybeUninit};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::life::Released;

use crate::mover::{self, Move, MoveEnd, NotBegun, Stands};
use crate::{
    End, Ended, Live, LiveRuns, LiveStopped, Network, Order, Permit, Request, TokensEnded,
    Unreached,
};

#[cfg(test)]
mod tests;

/// How many tickets the radio's lane has.
pub const RADIO_TICKETS: usize = 2;

/// The controller's two tickets, by what they stand for.
#[derive(Debug)]
pub struct RadioTickets<T> {
    /// Of what is asked: one thing at a time.
    pub asks: T,
    /// Of the run: with the controller while there is none that it has not heard the end of.
    pub runs: T,
}

impl<T> RadioTickets<T> {
    /// The tickets of a new lane.
    pub fn of([asks, runs]: [T; RADIO_TICKETS]) -> Self {
        Self { asks, runs }
    }

    /// The tickets, for the lane's reunion.
    pub fn into_lane(self) -> [T; RADIO_TICKETS] {
        [self.asks, self.runs]
    }
}

/// What a controller asks of the radio, over channels `C`.
#[must_use = "a command holds its tickets"]
#[derive(Debug)]
pub enum RadioCommand<T, C> {
    /// It is to run on this channel.
    Run {
        asks: T,
        runs: T,
        on: C,
    },
    Move(T, Move<C>),
    /// It is to stop, the installation kept.
    Halt(T),
    /// The installation goes. It is asked with the controller's tokens of the installation ended, and
    /// nothing is asked behind it.
    Release(T, Network),
}

/// One entry of the lane on its way down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioWord<C> {
    /// The run's ticket, in front of the run that it is for.
    RunsTicket,
    Run(C),
    Move(Move<C>),
    Halt,
    Release(Network),
}

impl<T, C> RadioCommand<T, C> {
    /// Its entries, in their order.
    pub fn part(self, mut send: impl FnMut(T, RadioWord<C>)) {
        match self {
            Self::Run { asks, runs, on } => {
                send(runs, RadioWord::RunsTicket);
                send(asks, RadioWord::Run(on));
            }
            Self::Move(asks, order) => send(asks, RadioWord::Move(order)),
            Self::Halt(asks) => send(asks, RadioWord::Halt),
            Self::Release(asks, network) => send(asks, RadioWord::Release(network)),
        }
    }
}

/// Why the radio does not run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotStarted {
    Unreached(Unreached),
    /// The end of the run before was not heard yet: the run's ticket is not with this one.
    LastNotOver,
}

/// Why a move did not come to its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotMoved {
    /// It did not begin, and the radio runs where it ran.
    Stays(NotBegun),
    /// There is no run.
    NoRun,
    /// The run ended with it.
    Failed(Unreached),
}

/// What a command of the controller's came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioAnswer {
    /// The radio runs, its data flows and its gate is open.
    Started,
    NotStarted(NotStarted),
    /// The radio stands where the move ends, an absence's at home. The next target time of a BSS that
    /// runs.
    Moved {
        next_beacon: Option<Instant>,
    },
    NotMoved(NotMoved),
    /// The radio is stopped.
    Halted,
    Released,
}

/// One entry of the lane on its way up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioEndWord {
    /// The run is over, with the run's ticket.
    RunOver,
    /// What was asked ended, with the other.
    Answer(RadioAnswer),
}

/// An end with the ticket that it brings home.
#[must_use = "an end holds a ticket"]
#[derive(Debug)]
pub enum RadioEnded<T> {
    /// The ticket of [`RadioTickets::runs`].
    RunOver(T),
    /// The ticket of [`RadioTickets::asks`].
    Answer(T, RadioAnswer),
}

impl<T> RadioEnded<T> {
    /// The two of a lane's entry.
    pub fn join((ticket, word): (T, RadioEndWord)) -> Self {
        match word {
            RadioEndWord::RunOver => Self::RunOver(ticket),
            RadioEndWord::Answer(answer) => Self::Answer(ticket, answer),
        }
    }
}

/// What comes to the keeper from the two machines.
#[derive(Debug)]
pub enum Input<'id, C> {
    /// A request of its own ended, or the release.
    Ended(Ended<'id>),
    /// The run is over by itself: the port needed a stop.
    Interrupted,
    /// The installation is to have no tokens of the controller's any more.
    EndTokens(Order<'id>),
    /// Its move ended.
    Moved(MoveEnd<'id, C>),
}

/// What the keeper has done next.
#[must_use = "what it asks holds the permit"]
#[derive(Debug)]
pub enum Does<'id, C> {
    Nothing,
    /// This of the installation's machine.
    Ask(Request<'id, C>),
    /// This of the mover.
    Walk(mover::Input<'id, C>),
    /// The installation's machine is told so.
    TokensEnded(TokensEnded<'id>),
    /// The installation is released, and its scope returns with this.
    Released(Released<'id>),
}

/// The radio at rest, for as long as nothing is asked: a command is taken here.
#[derive(Debug)]
enum AtRest<'id, C, T> {
    /// Stopped, the run's ticket with the controller.
    Stopped(LiveStopped<'id>),
    /// Stopped, the run's ticket here: its run follows.
    Ready(LiveStopped<'id>, T),
    Runs(Stands<'id, C>, T),
}

/// The keeper's place. The run's ticket lies in each state that a run has; the permit lies here at
/// rest, and otherwise in the request or the move that is out.
#[derive(Debug)]
enum At<'id, C, T> {
    Rest(AtRest<'id, C, T>),
    Starts {
        asks: T,
        runs: T,
        on: C,
    },
    Moves {
        asks: T,
        runs: T,
    },
    /// The run is over: its move is given up, or its halt is asked. `then` is what ended it, told
    /// behind it.
    Falls {
        runs: T,
        then: Option<(T, RadioAnswer)>,
    },
    Releases {
        asks: T,
        runs: Option<T>,
    },
    Released,
    /// Taken out for the length of one step, which puts the next.
    Out,
}

/// The keeper, over tickets `T`. It is built in its place and reached by `&mut`.
#[derive(Debug)]
pub struct Keeper<'id, C, T> {
    at: At<'id, C, T>,
}

impl<'id, C, T> Keeper<'id, C, T> {
    /// The keeper of a stopped radio, with the first permit that the installation's machine gave,
    /// written into `place`.
    pub fn place<'p>(place: &'p mut MaybeUninit<Self>, permit: LiveStopped<'id>) -> &'p mut Self {
        place.write(Self {
            at: At::Rest(AtRest::Stopped(permit)),
        })
    }
}

/// What is under way with the radio ([`Keeper::stands`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioStands {
    /// It runs and nothing is asked of it: neither of the two machines waits for anything, and what comes next is
    /// a command, or the port's need of a stop.
    Runs,
    /// It is stopped, or on its way from one to another: a machine may go on at any wake.
    Otherwise,
}

impl<C, T> Keeper<'_, C, T> {
    /// Whether the radio runs with nothing under way.
    pub const fn stands(&self) -> RadioStands {
        match &self.at {
            At::Rest(AtRest::Runs(..)) => RadioStands::Runs,
            At::Rest(AtRest::Stopped(_) | AtRest::Ready(..))
            | At::Starts { .. }
            | At::Moves { .. }
            | At::Falls { .. }
            | At::Releases { .. }
            | At::Released
            | At::Out => RadioStands::Otherwise,
        }
    }
}

impl<'id, C: Copy, T> Keeper<'id, C, T> {
    /// Take the next command that `next` gives, while the radio is at rest: `None` when it is not or
    /// nothing is there. What lies in the lane meanwhile waits for the end of what is under way.
    pub fn take(
        &mut self,
        next: impl FnOnce() -> Option<(T, RadioWord<C>)>,
        up: &mut impl FnMut(T, RadioEndWord),
    ) -> Option<Does<'id, C>> {
        let At::Rest(_) = &self.at else {
            return None;
        };
        let (ticket, word) = next()?;
        match mem::replace(&mut self.at, At::Out) {
            At::Rest(rest) => Some(self.word(rest, ticket, word, up)),
            at @ (At::Starts { .. }
            | At::Moves { .. }
            | At::Falls { .. }
            | At::Releases { .. }
            | At::Released
            | At::Out) => {
                self.at = at;
                None
            }
        }
    }

    fn word(
        &mut self,
        rest: AtRest<'id, C, T>,
        ticket: T,
        word: RadioWord<C>,
        up: &mut impl FnMut(T, RadioEndWord),
    ) -> Does<'id, C> {
        let answers = RadioEndWord::Answer;
        match (word, rest) {
            (RadioWord::RunsTicket, AtRest::Stopped(permit)) => {
                self.at = At::Rest(AtRest::Ready(permit, ticket));
            }
            // A second one would be of a run that never was.
            (RadioWord::RunsTicket, rest @ (AtRest::Ready(..) | AtRest::Runs(..))) => {
                up(ticket, RadioEndWord::RunOver);
                self.at = At::Rest(rest);
            }
            (RadioWord::Run(on), AtRest::Ready(permit, runs)) => {
                self.at = At::Starts {
                    asks: ticket,
                    runs,
                    on,
                };
                return Does::Ask(Request::run(permit, on, None));
            }
            (RadioWord::Run(_), rest @ (AtRest::Stopped(_) | AtRest::Runs(..))) => {
                let why = NotStarted::LastNotOver;
                up(ticket, answers(RadioAnswer::NotStarted(why)));
                self.at = At::Rest(rest);
            }
            (RadioWord::Move(order), AtRest::Runs(stands, runs)) => {
                self.at = At::Moves { asks: ticket, runs };
                return Does::Walk(mover::Input::Order(order, stands));
            }
            (RadioWord::Move(_), rest @ (AtRest::Stopped(_) | AtRest::Ready(..))) => {
                up(ticket, answers(RadioAnswer::NotMoved(NotMoved::NoRun)));
                self.at = At::Rest(rest);
            }
            (RadioWord::Halt, AtRest::Runs(Stands { permit, .. }, runs)) => {
                let then = Some((ticket, RadioAnswer::Halted));
                return self.falls(runs, then, running(permit), up);
            }
            (RadioWord::Halt, rest @ (AtRest::Stopped(_) | AtRest::Ready(..))) => {
                up(ticket, answers(RadioAnswer::Halted));
                self.at = At::Rest(rest);
            }
            (RadioWord::Release(network), rest) => {
                let (live, runs) = match rest {
                    AtRest::Stopped(permit) => (Live::Stopped(permit), None),
                    AtRest::Ready(permit, runs) => (Live::Stopped(permit), Some(runs)),
                    AtRest::Runs(Stands { permit, .. }, runs) => {
                        (Live::Running(permit), Some(runs))
                    }
                };
                self.at = At::Releases { asks: ticket, runs };
                return Does::Ask(Request::release(Permit::Live(live), network, None));
            }
        }
        Does::Nothing
    }

    /// What comes of the two machines.
    pub fn step(
        &mut self,
        input: Input<'id, C>,
        up: &mut impl FnMut(T, RadioEndWord),
    ) -> Does<'id, C> {
        match input {
            Input::EndTokens(order) => Does::TokensEnded(order.ended()),
            Input::Interrupted => self.interrupted(up),
            Input::Ended(Ended::Request(end, permit)) => self.ended(end, permit, up),
            Input::Ended(Ended::Released(released)) => {
                match mem::replace(&mut self.at, At::Released) {
                    At::Releases { asks, runs } => {
                        if let Some(runs) = runs {
                            up(runs, RadioEndWord::RunOver);
                        }
                        up(asks, RadioEndWord::Answer(RadioAnswer::Released));
                    }
                    // Nothing else releases it.
                    at @ (At::Rest(_)
                    | At::Starts { .. }
                    | At::Moves { .. }
                    | At::Falls { .. }
                    | At::Released
                    | At::Out) => self.at = at,
                }
                Does::Released(released)
            }
            Input::Moved(end) => self.moved(end, up),
        }
    }

    fn interrupted(&mut self, up: &mut impl FnMut(T, RadioEndWord)) -> Does<'id, C> {
        match mem::replace(&mut self.at, At::Out) {
            At::Rest(AtRest::Runs(Stands { permit, .. }, runs)) => {
                self.falls(runs, None, running(permit), up)
            }
            // The permit is the mover's.
            At::Moves { asks, runs } => {
                let answer = RadioAnswer::NotMoved(NotMoved::Failed(Unreached::Interrupted));
                self.at = At::Falls {
                    runs,
                    then: Some((asks, answer)),
                };
                Does::Walk(mover::Input::GiveUp)
            }
            // No run is told of twice.
            at @ (At::Rest(AtRest::Stopped(_) | AtRest::Ready(..))
            | At::Starts { .. }
            | At::Falls { .. }
            | At::Releases { .. }
            | At::Released
            | At::Out) => {
                self.at = at;
                Does::Nothing
            }
        }
    }

    /// A request of the keeper's ended: a start or a halt.
    fn ended(
        &mut self,
        end: Result<End, Unreached>,
        permit: Permit<'id>,
        up: &mut impl FnMut(T, RadioEndWord),
    ) -> Does<'id, C> {
        match (mem::replace(&mut self.at, At::Out), end, permit) {
            (At::Starts { asks, runs, on }, Ok(_), Permit::Live(Live::Running(permit))) => {
                self.runs(Stands { permit, on }, runs);
                up(asks, RadioEndWord::Answer(RadioAnswer::Started));
                Does::Nothing
            }
            (At::Starts { asks, runs, .. }, end, permit) => {
                let why = match end {
                    Err(why) => why,
                    // It ran, and does not.
                    Ok(_) => Unreached::Interrupted,
                };
                let answer = RadioAnswer::NotStarted(NotStarted::Unreached(why));
                self.falls(runs, Some((asks, answer)), permit, up)
            }
            (At::Falls { runs, then }, _, permit) => self.falls(runs, then, permit, up),
            // It asked nothing.
            (
                at
                @ (At::Rest(_) | At::Moves { .. } | At::Releases { .. } | At::Released | At::Out),
                _,
                _,
            ) => {
                self.at = at;
                Does::Nothing
            }
        }
    }

    fn moved(
        &mut self,
        end: MoveEnd<'id, C>,
        up: &mut impl FnMut(T, RadioEndWord),
    ) -> Does<'id, C> {
        match mem::replace(&mut self.at, At::Out) {
            At::Moves { asks, runs } => {
                let failed = |why| RadioAnswer::NotMoved(NotMoved::Failed(why));
                let (stands, answer) = match end {
                    MoveEnd::NotBegun(why, stands) => {
                        (stands, RadioAnswer::NotMoved(NotMoved::Stays(why)))
                    }
                    MoveEnd::Moved {
                        next_beacon,
                        stands,
                    } => (stands, RadioAnswer::Moved { next_beacon }),
                    MoveEnd::GivenUp(permit) => {
                        let then = Some((asks, failed(Unreached::Interrupted)));
                        return self.falls(runs, then, running(permit), up);
                    }
                    MoveEnd::Failed(why, permit) => {
                        return self.falls(runs, Some((asks, failed(why))), permit, up);
                    }
                };
                self.runs(stands, runs);
                up(asks, RadioEndWord::Answer(answer));
                Does::Nothing
            }
            At::Falls { runs, then } => {
                let permit = match end {
                    MoveEnd::NotBegun(_, Stands { permit, .. })
                    | MoveEnd::Moved {
                        stands: Stands { permit, .. },
                        ..
                    }
                    | MoveEnd::GivenUp(permit) => running(permit),
                    MoveEnd::Failed(_, permit) => permit,
                };
                self.falls(runs, then, permit, up)
            }
            // It ordered none.
            at @ (At::Rest(_)
            | At::Starts { .. }
            | At::Releases { .. }
            | At::Released
            | At::Out) => {
                self.at = at;
                Does::Nothing
            }
        }
    }

    fn runs(&mut self, stands: Stands<'id, C>, runs: T) {
        self.at = At::Rest(AtRest::Runs(stands, runs));
    }

    /// The run is over: by the permit of one its halt is asked, and by the permit of a stopped radio
    /// both ends go up, the run's first.
    fn falls(
        &mut self,
        runs: T,
        then: Option<(T, RadioAnswer)>,
        permit: Permit<'id>,
        up: &mut impl FnMut(T, RadioEndWord),
    ) -> Does<'id, C> {
        self.at = match permit {
            Permit::Live(permit @ Live::Running(_)) => {
                self.at = At::Falls { runs, then };
                return Does::Ask(Request::halt(permit, None));
            }
            Permit::Live(Live::Stopped(permit)) => At::Rest(AtRest::Stopped(permit)),
            // The installation has its release alone before it.
            Permit::Spent(_) => At::Released,
        };
        up(runs, RadioEndWord::RunOver);
        if let Some((ticket, answer)) = then {
            up(ticket, RadioEndWord::Answer(answer));
        }
        Does::Nothing
    }
}

const fn running(permit: LiveRuns<'_>) -> Permit<'_> {
    Permit::Live(Live::Running(permit))
}
