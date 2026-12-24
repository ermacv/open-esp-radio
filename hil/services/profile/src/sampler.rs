//! Which function takes the time: the ticks of a sampler of the program
//! counter, taken by the host as they come.
//!
//! The image keeps few of them, so the host takes them during the case; a tick
//! that found no room is counted and not told. The service holds no table: it
//! moves the ticks, and the host names their functions.

use oer_portable_time_values::Duration;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The most ticks of one answer.
pub const MOST: usize = 32;

oer_protocols_hil_protocol::messages! {
    endpoint Start = "profile/sampler/start" => Started;
    topic Started = "profile/sampler/started";
    endpoint Stop = "profile/sampler/stop" => Stopping;
    topic Stopping = "profile/sampler/stopping";
    endpoint Take = "profile/sampler/take" => Taken;
    topic Taken = "profile/sampler/taken";
}

/// Start a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Start {
    pub period_micros: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Started {
    Started,
    /// One runs, or its account was not taken yet.
    Runs,
    /// The sampler takes no such period.
    PeriodRefused,
}

/// Ask the session that runs to stop: its next tick ends it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stop;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stopping {
    Asked,
    /// None runs.
    NoSession,
}

/// Take the ticks that wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Take;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Taken {
    /// In their order. A full answer says that more may wait.
    pub ticks: heapless::Vec<Tick, MOST>,
    pub session: Session,
}

/// Where a tick interrupted the hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Tick {
    pub pc: u32,
    /// The interrupted return address register, in an image that records it.
    pub caller: Option<u32>,
    /// The interrupted code's raw level.
    pub level: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Session {
    /// None since the last account was taken.
    None,
    Runs,
    /// It ended, and this and the earlier answers have all its ticks. Told
    /// once.
    Ended(Account),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Account {
    /// The ticks that came.
    pub ticks: u32,
    /// Those that found no room.
    pub missed: u32,
    pub end: End,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum End {
    Stopped,
    /// The sampler ended the session before it was stopped.
    RanOut,
}

oer_protocols_hil_agent::service! {
    /// The sampler's requests.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        Start(Start) => observe start,
        Stop(Stop) => observe stop,
        Take(Take) => observe take,
    }
}

/// The sampler an image brings. The right to its next session and the session
/// that runs are values of its own.
pub trait Sampler {
    /// The right to start a session.
    type Idle;
    /// A session that was started.
    type Runs;

    /// Start a session.
    ///
    /// # Errors
    ///
    /// The sampler takes no such period: the right comes back.
    fn start(&mut self, idle: Self::Idle, period: Duration) -> Result<Self::Runs, Self::Idle>;
    /// Ask the session to end at its next tick.
    fn stop(&mut self, runs: Self::Runs) -> Self::Runs;
    /// The account of the session, once it ended, with the right to the next.
    ///
    /// # Errors
    ///
    /// It runs still.
    fn ended(&mut self, runs: Self::Runs) -> Result<(Account, Self::Idle), Self::Runs>;
    /// The next tick that waits.
    fn tick(&mut self) -> Option<Tick>;
}

/// The session as the service knows it.
enum State<S: Sampler> {
    Idle(S::Idle),
    Runs(S::Runs),
    /// It ended, and ticks of it may still wait.
    Ended(Account, S::Idle),
}

/// The service over an image's sampler.
pub struct Served<S: Sampler> {
    sampler: S,
    /// An owner an observer gives away through `&mut self`: each answer takes
    /// the state and leaves the next one before it returns.
    state: Option<State<S>>,
}

impl<S: Sampler> Served<S> {
    pub const fn new(sampler: S, idle: S::Idle) -> Self {
        Self {
            sampler,
            state: Some(State::Idle(idle)),
        }
    }

    /// The ticks that wait, up to an answer's most.
    fn ticks(&mut self) -> heapless::Vec<Tick, MOST> {
        let mut ticks = heapless::Vec::new();
        while !ticks.is_full() {
            let Some(tick) = self.sampler.tick() else {
                break;
            };
            // There is room: the loop's condition.
            if ticks.push(tick).is_err() {
                break;
            }
        }
        ticks
    }
}

impl<S: Sampler> Observer for Served<S> {
    fn start(&mut self, request: Start) -> Started {
        let (state, answer) = match self.state.take() {
            Some(State::Idle(idle)) => match self
                .sampler
                .start(idle, Duration::from_micros(request.period_micros.into()))
            {
                Ok(runs) => (Some(State::Runs(runs)), Started::Started),
                Err(idle) => (Some(State::Idle(idle)), Started::PeriodRefused),
            },
            other => (other, Started::Runs),
        };
        self.state = state;
        answer
    }

    fn stop(&mut self, _: Stop) -> Stopping {
        let (state, answer) = match self.state.take() {
            Some(State::Runs(runs)) => {
                (Some(State::Runs(self.sampler.stop(runs))), Stopping::Asked)
            }
            other => (other, Stopping::NoSession),
        };
        self.state = state;
        answer
    }

    fn take(&mut self, _: Take) -> Taken {
        // The end before the ticks: what waits after it is all there is.
        let state = match self.state.take() {
            Some(State::Runs(runs)) => Some(match self.sampler.ended(runs) {
                Ok((account, idle)) => State::Ended(account, idle),
                Err(runs) => State::Runs(runs),
            }),
            other => other,
        };
        let ticks = self.ticks();
        let (state, session) = match state {
            Some(State::Ended(account, idle)) if !ticks.is_full() => {
                (Some(State::Idle(idle)), Session::Ended(account))
            }
            state @ Some(State::Runs(_) | State::Ended(..)) => (state, Session::Runs),
            state => (state, Session::None),
        };
        self.state = state;
        Taken { ticks, session }
    }
}

#[cfg(test)]
mod tests;
