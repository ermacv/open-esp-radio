//! The port's receive ring, served by the port's own task as it takes units down ([`Serving`]).

use oer_ip_espressif_wifi_mac_receive_order::Anomaly;
use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};

use crate::walk::{Ends, Stop};
use crate::{PortEnds, RingRecord, ServedRing, Service};

/// What the end of a service gives back, the server's ends as `A` ([`Ends`]).
pub struct Ended<A, R: ServedRing> {
    /// Where the spares rest, and the server's ends of the two queues.
    pub at: A,
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// What was served.
    pub record: RingRecord,
}

/// One service of the ring, counted: why it stopped.
///
/// # Errors
///
/// The walk's anomaly.
// As hot as the entries that call it: its place in SRAM does not hang on whether it is
// inlined there.
#[oer_portable_memory_hot::uncached]
#[optimize(speed)] fn service<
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

/// A published ring at work, its units going down a queue of `DOWN` cells and joined in `PLACES` long places
/// of `L` octets each. It serves as the port asks, by no entry of its own.
pub struct Serving<
    R: ServedRing<Spares: 'static>,
    const L: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    ring: R,
    walker: R::Enabled,
    ends: Ends<'static, 'static, R::Spares, L, L, DOWN, PLACES>,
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
    /// With an anomaly, which the port has not asked for yet: nothing is served after it.
    Anomaly(Anomaly<C>),
    /// The same, and the port's record has it.
    Told,
}

impl<R: ServedRing<Spares: 'static>, const L: usize, const DOWN: usize, const PLACES: usize>
    Serving<R, L, DOWN, PLACES>
{
    /// The service of the published `ring`, its walker enabled, over the server's ends: the acceptance point. The
    /// handler's line is closed until behind it ([`MacSeen::listen`](crate::MacSeen::listen)). Refuses nothing.
    /// Nothing is served yet: a walk is owed, and the port makes a round after it.
    pub fn start(
        at: Ends<'static, 'static, R::Spares, L, L, DOWN, PLACES>,
        ring: R,
        walker: R::Enabled,
    ) -> Self {
        Self {
            ring,
            walker,
            ends: at,
            record: RingRecord::default(),
            last: Last::Owed,
        }
    }

    /// The MAC said that it received since the last look: a walk is owed.
    #[optimize(speed)] pub fn came(&mut self) {
        match self.last {
            Last::Stopped(_) | Last::Owed => self.last = Last::Owed,
            Last::Anomaly(_) | Last::Told => {}
        }
    }

    /// The port asks whether a unit is down, and has a place for one: the ring is served where a walk is owed, or
    /// where the last one left its end unseen.
    #[optimize(speed)] pub fn look(&mut self) {
        match self.last {
            Last::Stopped(Stop::Walked) | Last::Anomaly(_) | Last::Told => {}
            Last::Owed
            | Last::Stopped(Stop::DownFull | Stop::NoSpare | Stop::NoPlace | Stop::Blocked(_)) => {
                self.serve();
            }
        }
    }

    /// The port takes units down now: the ring is served, whatever is owed.
    #[optimize(speed)] pub fn serve(&mut self) {
        if let Last::Anomaly(_) | Last::Told = self.last {
            return;
        }
        self.record.entries = self.record.entries.saturating_add(1);
        self.last = match service(&mut self.ring, &mut self.ends, &mut self.record) {
            Ok(stop) => Last::Stopped(stop),
            Err(anomaly) => Last::Anomaly(anomaly),
        };
    }

    /// Spares or long places went up: whether the port makes another round for what was left in the
    /// ring for want of them.
    pub fn went_up(&self) -> Rest {
        match self.last {
            // The MAC's next receive pends the port.
            Last::Stopped(Stop::Walked) | Last::Anomaly(_) | Last::Told => Rest::Signal,
            Last::Owed
            | Last::Stopped(Stop::DownFull | Stop::NoSpare | Stop::NoPlace | Stop::Blocked(_)) => {
                Rest::Round
            }
        }
    }

    /// Whether the ring stands for want of a long place: the last service left a unit for it.
    #[optimize(speed)] pub fn wants_place(&self) -> Signal {
        match self.last {
            Last::Stopped(Stop::NoPlace) => Signal::Raised,
            Last::Stopped(Stop::Walked | Stop::DownFull | Stop::NoSpare | Stop::Blocked(_))
            | Last::Owed
            | Last::Anomaly(_)
            | Last::Told => Signal::Quiet,
        }
    }

    /// What the walk saw that the hardware must not do, once: it needs the stop, and nothing is served until that.
    #[optimize(speed)] pub fn anomaly(&mut self) -> Option<Anomaly<R::Control>> {
        match self.last {
            Last::Anomaly(anomaly) => {
                self.last = Last::Told;
                Some(anomaly)
            }
            Last::Stopped(_) | Last::Owed | Last::Told => None,
        }
    }

    /// The end of the service, behind the handler's closed line, and what it had sent down brought home unread
    /// to `ends`, the port's. Refuses nothing.
    pub fn stop(
        self,
        ends: &PortEnds<R::Spares, L, DOWN, PLACES>,
    ) -> Ended<Ends<'static, 'static, R::Spares, L, L, DOWN, PLACES>, R> {
        let Self {
            mut ring,
            walker,
            ends: at,
            record,
            last: _,
        } = self;
        let edge = ring.stop(walker);
        ends.bring_home();
        Ended {
            at,
            ring,
            edge,
            record,
        }
    }
}

#[cfg(test)]
mod tests;
