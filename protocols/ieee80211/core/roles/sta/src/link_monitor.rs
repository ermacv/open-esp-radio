//! When a connected station's access point is lost.
//!
//! The access point is heard by its beacons and by what it answers to a probe. Behind a silence the
//! station asks for it with a few probes, and where none is answered the link is over. Whoever holds
//! the watch gives it the time and sends the probe.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};

/// How long a silent access point is waited for: a value of the composition's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaLinkPolicy {
    /// The silence behind which the access point is asked for.
    pub silence: NonZeroDuration,
    /// The same once it was heard while it was asked for.
    pub answered: NonZeroDuration,
    /// How long each probe waits for its answer.
    pub probe: NonZeroDuration,
    /// How many probes go before the access point is lost.
    pub probes: NonZeroU8,
    /// How many of them, from the first on, go to the access point alone. The others go to everybody.
    pub directed: u8,
}

/// Whom a probe asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProbeTo {
    AccessPoint,
    Everybody,
}

/// What the link needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LinkDue {
    /// A probe: [`LinkWatch::probed`] is told once it went.
    Probe(ProbeTo),
    /// No probe was answered: the access point is lost.
    Lost,
}

/// The watch over a link that stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LinkWatch {
    /// The access point was heard, and is not asked for before then.
    Heard { until: Instant },
    /// So many probes went since it was, and the last one waits for its answer until then.
    Asks { probes: NonZeroU8, until: Instant },
    /// It is asked by an SA Query, whose times are that procedure's.
    Queries,
}

impl LinkWatch {
    /// The link stands from `now` on.
    pub(crate) const fn begin(now: Instant, policy: &StaLinkPolicy) -> Self {
        Self::Heard {
            until: now.saturating_add(policy.silence.get()),
        }
    }

    /// For so long nobody of the network could say anything: none of it counts.
    pub(crate) const fn delayed(&mut self, by: Duration) {
        if let Self::Heard { until } | Self::Asks { until, .. } = self {
            *until = until.saturating_add(by);
        }
    }

    /// The access point was heard.
    pub(crate) const fn heard(&mut self, now: Instant, policy: &StaLinkPolicy) {
        let silence = match self {
            Self::Heard { .. } => policy.silence,
            Self::Asks { .. } | Self::Queries => policy.answered,
        };
        *self = Self::Heard {
            until: now.saturating_add(silence.get()),
        };
    }

    /// What is next, at [`Self::until`].
    const fn next(&self, policy: &StaLinkPolicy) -> LinkDue {
        let went = match self {
            Self::Heard { .. } | Self::Queries => 0,
            Self::Asks { probes, .. } => probes.get(),
        };
        if went >= policy.probes.get() {
            LinkDue::Lost
        } else if went < policy.directed {
            LinkDue::Probe(ProbeTo::AccessPoint)
        } else {
            LinkDue::Probe(ProbeTo::Everybody)
        }
    }

    const fn until(&self) -> Option<Instant> {
        match self {
            Self::Heard { until } | Self::Asks { until, .. } => Some(*until),
            Self::Queries => None,
        }
    }

    /// An SA Query asks for the access point from now on.
    pub(crate) const fn queried(&mut self) {
        *self = Self::Queries;
    }

    /// What the link needs at `now`; `None`: nothing yet.
    pub(crate) fn due(&self, now: Instant, policy: &StaLinkPolicy) -> Option<LinkDue> {
        (now >= self.until()?).then(|| self.next(policy))
    }

    /// The probe that was due went at `now`.
    pub(crate) const fn probed(&mut self, now: Instant, policy: &StaLinkPolicy) {
        let probes = match self {
            Self::Heard { .. } | Self::Queries => NonZeroU8::MIN,
            Self::Asks { probes, .. } => probes.saturating_add(1),
        };
        *self = Self::Asks {
            probes,
            until: now.saturating_add(policy.probe.get()),
        };
    }

    /// When the link needs something next. A probe that cannot go now goes with what lets it.
    pub(crate) const fn deadline(
        &self,
        goes: ProbeGoes,
        policy: &StaLinkPolicy,
    ) -> Option<Instant> {
        match (self.next(policy), goes) {
            (LinkDue::Probe(_), ProbeGoes::Later) => None,
            (LinkDue::Probe(_), ProbeGoes::Now) | (LinkDue::Lost, _) => self.until(),
        }
    }
}

/// Whether a probe can go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProbeGoes {
    Now,
    Later,
}

#[cfg(test)]
pub(crate) mod tests;
