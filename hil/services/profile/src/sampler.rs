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

/// The sampler an image brings. How it stands is its own to know.
pub trait Sampler {
    /// Start a session, if none runs and it takes the period.
    fn start(&mut self, period: Duration) -> Started;
    /// Ask the session that runs to end at its next tick.
    fn stop(&mut self) -> Stopping;
    /// The account of a session that ended since it was asked last, once.
    fn ended(&mut self) -> Option<Account>;
    /// How many ticks wait.
    fn waits(&self) -> usize;
    /// The next tick that waits.
    fn tick(&self) -> Option<Tick>;
    /// Ready once [`MOST`] ticks wait or the session ended; if not, `cx` hears of either.
    fn poll_ticks(&mut self, cx: &mut Context<'_>) -> Poll<()>;
}

/// How far the stream of a session's ticks came.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stream {
    Closed,
    Open,
    /// The session ended, and ticks of it may still wait.
    Last(Account),
}

/// The service over an image's sampler.
pub struct Served<S: Sampler> {
    sampler: S,
    stream: Stream,
}

impl<S: Sampler> Served<S> {
    pub const fn new(sampler: S) -> Self {
        Self {
            sampler,
            stream: Stream::Closed,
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
        if self.stream != Stream::Closed {
            return Opened::Stream(Started::Runs);
        }
        let started = self
            .sampler
            .start(Duration::from_micros(request.period_micros.into()));
        match started {
            Started::Started | Started::Runs => {
                self.stream = Stream::Open;
                Opened::Stream(started)
            }
            Started::PeriodRefused => Opened::Nothing(started),
        }
    }

    fn poll_ticks(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        match self.stream {
            Stream::Open => self.sampler.poll_ticks(cx),
            Stream::Last(_) => Poll::Ready(()),
            Stream::Closed => Poll::Pending,
        }
    }

    fn stop(&mut self, _: Stop) -> Stopping {
        match self.stream {
            Stream::Open => self.sampler.stop(),
            Stream::Closed | Stream::Last(_) => Stopping::NoSession,
        }
    }

    fn next_ticks(&mut self) -> Option<Telling<'_, S>> {
        // The end before the ticks: what waits after it is all there is.
        if self.stream == Stream::Open
            && let Some(account) = self.sampler.ended()
        {
            self.stream = Stream::Last(account);
        }
        let waits = self.sampler.waits();
        let session = match self.stream {
            Stream::Closed => return None,
            Stream::Open if waits == 0 => return None,
            Stream::Last(account) if waits <= MOST => {
                self.stream = Stream::Closed;
                Session::Ended(account)
            }
            Stream::Open | Stream::Last(_) => Session::Runs,
        };
        Some(Telling {
            ticks: Ticks {
                sampler: &self.sampler,
                count: Length::clamped(waits),
            },
            session,
        })
    }
}

#[cfg(test)]
mod tests;
