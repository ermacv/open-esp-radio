//! Who serves the port's receive ring: the port's own task, as it stages ([`TaskServer`]). The port asks
//! it by [`RingServer`].

use core::convert::Infallible;
use core::task::Context;

use oer_ip_espressif_wifi_mac_receive_order::Anomaly;
use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};

use crate::walk::{Ends, Stop};
use crate::{RingOutcome, RingRecord, ServedRing, Service};

/// Who serves a ring whose units go down a queue of `DOWN` cells, and whose `PLACES` long places
/// hold `L` octets each.
pub trait RingServer<const L: usize, const DOWN: usize, const PLACES: usize> {
    /// The ring served.
    type Ring: ServedRing;
    /// The proof that the port runs where the server's operations may.
    type Hart;
    /// The server at rest: what its start takes beside the ring.
    type Resting;
    /// The server at work, held by the port until its stop.
    type Serving;
    /// Its stop under way, where its end is waited for; [`Infallible`] where it ends at once.
    type Stops;

    /// Serve the published `ring`, its walker enabled: the acceptance point. Refuses nothing.
    fn start(
        &mut self,
        at: Self::Resting,
        ring: Self::Ring,
        walker: <Self::Ring as ServedRing>::Enabled,
        hart: &Self::Hart,
    ) -> Self::Serving;
    /// The MAC said that it received since the last look: whoever serves in the port's task owes a
    /// walk.
    fn came(&self, serving: &mut Self::Serving);
    /// The port asks whether a unit is down, and has a place for one: whoever serves in the port's
    /// task serves here where a walk is owed, or where the last one left the ring's end unseen.
    fn look(&self, serving: &mut Self::Serving);
    /// The port takes units down now: whoever serves in the port's task serves here, whatever is
    /// owed.
    fn serve(&self, serving: &mut Self::Serving);
    /// Spares or long places went up: whether the port makes another round for what was left in the
    /// ring for want of them, or is told of it.
    fn went_up(&mut self, serving: &mut Self::Serving, hart: &Self::Hart) -> Rest;
    /// Whether the ring stands for want of a long place: the last service left a unit for it, and no
    /// place went up since.
    fn wants_place(&mut self, serving: &mut Self::Serving) -> Signal;
    /// Whether the walk saw what the hardware must not do. Raised, it stands until the stop, and
    /// nothing is served.
    fn needs_stop(&mut self, serving: &mut Self::Serving) -> Signal;
    /// End the service. What it sent down before is still down: the port brings it home.
    fn stop(
        &mut self,
        serving: Self::Serving,
        hart: &Self::Hart,
    ) -> Ending<Ended<Self::Resting, Self::Ring>, Self::Stops>;
    /// The end of the service whose stop is under way.
    ///
    /// # Errors
    ///
    /// Its stop is under way still. The port's task is woken as it ends.
    fn poll_ended(
        &mut self,
        stops: Self::Stops,
        hart: &Self::Hart,
        cx: &mut Context<'_>,
    ) -> Result<Ended<Self::Resting, Self::Ring>, Self::Stops>;
}

/// What a stop of a service came to at once.
#[must_use = "a service that stops is polled to its end"]
pub enum Ending<E, S> {
    /// It ended.
    Ended(E),
    /// Its end is waited for.
    Waits(S),
}

/// What a server's stop gives back.
pub struct Ended<A, R: ServedRing> {
    /// The server at rest.
    pub at: A,
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// What was served.
    pub record: RingRecord,
    /// How the service ended.
    pub outcome: RingOutcome<R::Control>,
}

/// One service of the ring, counted: why it stopped.
///
/// # Errors
///
/// The walk's anomaly.
// As hot as the entries that call it: its place in SRAM does not hang on whether it is
// inlined there.
#[oer_portable_memory_hot::uncached]
fn service<
    R: ServedRing,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
>(
    ring: &mut R,
    ends: &mut Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    record: &mut RingRecord,
) -> Result<Stop, Anomaly<R::Control>> {
    let Service { served, end } = ring.serve(ends);
    record.count(&served);
    end.map(|()| served.stop)
}

/// The ring served by the port's own task, each time it takes units down. It holds nothing between
/// two runs: what serves is its [`TaskServes`].
pub struct TaskServer<R, const LONGEST: usize>(core::marker::PhantomData<fn() -> R>);

impl<R, const LONGEST: usize> TaskServer<R, LONGEST> {
    /// The server of the rings `R`, of units of `LONGEST` octets at most.
    pub const fn new() -> Self {
        Self(core::marker::PhantomData)
    }
}

impl<R, const LONGEST: usize> Default for TaskServer<R, LONGEST> {
    fn default() -> Self {
        Self::new()
    }
}

/// The port's task at work on its ring.
pub struct TaskServes<
    R: ServedRing<Spares: 'static>,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    ring: R,
    walker: R::Enabled,
    ends: Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    record: RingRecord,
    last: Last<R::Control>,
}

/// How the last service ended, and what came behind it.
enum Last<C> {
    /// By this, and the MAC said of no unit since.
    Stopped(Stop),
    /// None was made since the start, or since the MAC said that it received. It stands until one
    /// is: a look that has no free place serves nothing, and the unit has no other word.
    Owed,
    /// With an anomaly: nothing is served after it.
    Anomaly(Anomaly<C>),
}

impl<
    R: ServedRing<Spares: 'static>,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> RingServer<L, DOWN, PLACES> for TaskServer<R, LONGEST>
{
    type Ring = R;
    type Hart = ();
    /// Where the spares rest, and the server's ends of the two queues.
    type Resting = Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>;
    type Serving = TaskServes<R, L, LONGEST, DOWN, PLACES>;
    type Stops = Infallible;

    /// Nothing is served yet: a walk is owed.
    fn start(
        &mut self,
        at: Self::Resting,
        ring: R,
        walker: R::Enabled,
        (): &(),
    ) -> TaskServes<R, L, LONGEST, DOWN, PLACES> {
        TaskServes {
            ring,
            walker,
            ends: at,
            record: RingRecord::default(),
            last: Last::Owed,
        }
    }

    fn came(&self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) {
        match serving.last {
            Last::Stopped(_) | Last::Owed => serving.last = Last::Owed,
            Last::Anomaly(_) => {}
        }
    }

    fn look(&self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) {
        match serving.last {
            Last::Stopped(Stop::Walked) | Last::Anomaly(_) => {}
            Last::Owed
            | Last::Stopped(Stop::DownFull | Stop::NoSpare | Stop::NoPlace | Stop::Blocked(_)) => {
                RingServer::serve(self, serving);
            }
        }
    }

    fn serve(&self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) {
        if let Last::Anomaly(_) = serving.last {
            return;
        }
        serving.record.entries = serving.record.entries.saturating_add(1);
        serving.last = match service(&mut serving.ring, &mut serving.ends, &mut serving.record) {
            Ok(stop) => Last::Stopped(stop),
            Err(anomaly) => Last::Anomaly(anomaly),
        };
    }

    fn went_up(&mut self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>, (): &()) -> Rest {
        match serving.last {
            // The MAC's next receive pends the port.
            Last::Stopped(Stop::Walked) | Last::Anomaly(_) => Rest::Signal,
            Last::Owed
            | Last::Stopped(Stop::DownFull | Stop::NoSpare | Stop::NoPlace | Stop::Blocked(_)) => {
                Rest::Round
            }
        }
    }

    fn wants_place(&mut self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) -> Signal {
        match serving.last {
            Last::Stopped(Stop::NoPlace) => Signal::Raised,
            Last::Stopped(Stop::Walked | Stop::DownFull | Stop::NoSpare | Stop::Blocked(_))
            | Last::Owed
            | Last::Anomaly(_) => Signal::Quiet,
        }
    }

    fn needs_stop(&mut self, serving: &mut TaskServes<R, L, LONGEST, DOWN, PLACES>) -> Signal {
        match serving.last {
            Last::Anomaly(_) => Signal::Raised,
            Last::Stopped(_) | Last::Owed => Signal::Quiet,
        }
    }

    fn stop(
        &mut self,
        serving: TaskServes<R, L, LONGEST, DOWN, PLACES>,
        (): &(),
    ) -> Ending<Ended<Self::Resting, R>, Infallible> {
        let TaskServes {
            mut ring,
            walker,
            ends,
            record,
            last,
        } = serving;
        let edge = ring.stop(walker);
        Ending::Ended(Ended {
            at: ends,
            ring,
            edge,
            record,
            outcome: match last {
                Last::Stopped(_) | Last::Owed => RingOutcome::Stopped,
                Last::Anomaly(anomaly) => RingOutcome::AfterAnomaly(anomaly),
            },
        })
    }

    fn poll_ended(
        &mut self,
        stops: Infallible,
        (): &(),
        _: &mut Context<'_>,
    ) -> Result<Ended<Self::Resting, R>, Infallible> {
        match stops {}
    }
}
