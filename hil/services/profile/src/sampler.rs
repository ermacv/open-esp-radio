//! Which function takes the time: the ticks of a sampler of the program
//! counter, told by a stream as they come.
//!
//! The image keeps few of them, so they go during the case, up to [`MOST`] at
//! once; a tick that found no room is counted and not told. The service holds no table: it
//! moves the ticks, and the host names their functions.

use core::task::{Context, Poll};

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Length;
use oer_protocols_host_link_device::serve::Opened;
use oer_protocols_host_link_wire::Message;
use postcard_schema::{Schema, schema::NamedType};
use serde::ser::{Error as _, SerializeSeq as _, SerializeStruct as _};
use serde::{Deserialize, Serialize, Serializer};

/// The most ticks of one event.
pub const MOST: usize = 30;

oer_protocols_host_link_wire::messages! {
    stream Start = "profile/sampler/start" => Started, Told;
    topic Started = "profile/sampler/started";
    endpoint Stop = "profile/sampler/stop" => Stopping;
    topic Stopping = "profile/sampler/stopping";
    topic Told = "profile/sampler/told";
}

/// Start a session, whose ticks the stream tells until its account.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Start {
    pub period_micros: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Started {
    Started,
    /// One runs, or its account was not told yet: the stream goes on with that one.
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

/// An event of the session: ticks, and how it stands behind them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Told {
    /// In their order.
    pub ticks: heapless::Vec<Tick, MOST>,
    pub session: Session,
}

/// Where a tick interrupted the hart, and where the other one was.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Tick {
    pub pc: u32,
    /// The interrupted return address register, in an image that records it.
    pub caller: Option<u32>,
    /// The interrupted code's raw level.
    pub level: u8,
    /// Hart 1's program counter at the tick, in an image that runs it: neither its level nor a
    /// caller is known.
    pub beside: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Session {
    Runs,
    /// It ended, and this and the earlier events have all its ticks: the last event.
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

oer_protocols_host_link_device::service! {
    /// The sampler's requests.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Start(Start) => stream start (poll_ticks, next_ticks: Ticks),
        Stop(Stop) => observe stop,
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
    /// How many ticks wait.
    fn waits(&self) -> usize;
    /// The next tick that waits.
    fn tick(&self) -> Option<Tick>;
    /// Ready once [`MOST`] ticks wait or the session `runs` ended; if not, `cx` hears of either.
    fn poll_ticks(&mut self, runs: &Self::Runs, cx: &mut Context<'_>) -> Poll<()>;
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
    /// An owner an observer gives away through `&mut self`: each call takes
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
}

/// [`Told`] as the device writes it: each tick goes from its queue into the frame.
pub struct Telling<'s, S> {
    ticks: Ticks<'s, S>,
    session: Session,
}

/// So many of the ticks that wait in the sampler.
struct Ticks<'s, S> {
    sampler: &'s S,
    count: Length<MOST>,
}

impl<S> Schema for Telling<'_, S> {
    const SCHEMA: &'static NamedType = Told::SCHEMA;
}

impl<S: Sampler> Message for Telling<'_, S> {
    const PATH: &'static str = Told::PATH;
}

impl<S: Sampler> Serialize for Telling<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut told = serializer.serialize_struct("Told", 2)?;
        told.serialize_field("ticks", &self.ticks)?;
        told.serialize_field("session", &self.session)?;
        told.end()
    }
}

impl<S: Sampler> Serialize for Ticks<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut ticks = serializer.serialize_seq(Some(self.count.get()))?;
        for _ in 0..self.count.get() {
            // As many wait as were counted, and nobody else takes them.
            let tick = self
                .sampler
                .tick()
                .ok_or_else(|| T::Error::custom("no tick"))?;
            ticks.serialize_element(&tick)?;
        }
        ticks.end()
    }
}

impl<S: Sampler> Observer for Served<S> {
    type Ticks<'e>
        = Telling<'e, S>
    where
        Self: 'e;

    fn start(&mut self, request: Start) -> Opened<Started> {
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
        match answer {
            Started::Started | Started::Runs => Opened::Stream(answer),
            Started::PeriodRefused => Opened::Nothing(answer),
        }
    }

    fn poll_ticks(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        match &self.state {
            Some(State::Runs(runs)) => self.sampler.poll_ticks(runs, cx),
            Some(State::Ended(..)) => Poll::Ready(()),
            Some(State::Idle(_)) | None => Poll::Pending,
        }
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

    fn next_ticks(&mut self) -> Option<Telling<'_, S>> {
        // The end before the ticks: what waits after it is all there is.
        let state = match self.state.take()? {
            State::Runs(runs) => match self.sampler.ended(runs) {
                Ok((account, idle)) => State::Ended(account, idle),
                Err(runs) => State::Runs(runs),
            },
            state => state,
        };
        let waits = self.sampler.waits();
        let (state, session) = match state {
            State::Ended(account, idle) if waits <= MOST => {
                (State::Idle(idle), Some(Session::Ended(account)))
            }
            State::Idle(idle) => (State::Idle(idle), None),
            State::Runs(runs) if waits == 0 => (State::Runs(runs), None),
            state => (state, Some(Session::Runs)),
        };
        self.state = Some(state);
        Some(Telling {
            ticks: Ticks {
                sampler: &self.sampler,
                count: Length::clamped(waits),
            },
            session: session?,
        })
    }
}

#[cfg(test)]
mod tests;
