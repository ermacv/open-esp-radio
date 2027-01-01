//! The interval in which a station's network is silent (IEEE Std 802.11-2024, 11.8.3), and what may
//! begin before it.

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::RemainingLifetime;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;

/// An interval in which nothing of a station's goes on its network's channel. Every exchange that
/// begins before it ends by its beginning, the answer with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuietInterval {
    from: Instant,
    until: Instant,
    on: Channel,
}

impl QuietInterval {
    /// That of the network on the channel `on`. `None`: it does not end behind its beginning.
    ///
    /// `from` lies before the network's own beginning by what its controller keeps in hand, which is more
    /// than a pass of the engine lasts: a chain is reckoned from the beginning of its pass, and begins as
    /// much later as that has run.
    pub fn new(from: Instant, until: Instant, on: Channel) -> Option<Self> {
        (from < until).then_some(Self { from, until, on })
    }

    /// By when what goes before it has ended.
    pub const fn from(&self) -> Instant {
        self.from
    }

    /// When it is over.
    pub const fn until(&self) -> Instant {
        self.until
    }
}

/// The quiet intervals of a station's network, as of the last [`Self::passes`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NetworkQuiet {
    /// None is known.
    No,
    /// This is the next.
    Ahead(QuietInterval),
    /// One runs, on this channel until then.
    Runs { until: Instant, on: Channel },
}

impl NetworkQuiet {
    pub(crate) const fn of(next: Option<QuietInterval>) -> Self {
        match next {
            Some(interval) => Self::Ahead(interval),
            None => Self::No,
        }
    }

    /// It is `now`: one begins or ends.
    #[optimize(speed)] pub(crate) fn passes(&mut self, now: Instant) {
        if let Self::Ahead(QuietInterval { from, until, on }) = *self
            && from <= now
        {
            *self = Self::Runs { until, on };
        }
        if let Self::Runs { until, .. } = *self
            && until <= now
        {
            *self = Self::No;
        }
    }

    #[optimize(speed)] pub(crate) const fn runs(&self) -> bool {
        matches!(self, Self::Runs { .. })
    }

    /// When the next one is over.
    #[optimize(speed)] pub(crate) const fn until(&self) -> Option<Instant> {
        match self {
            Self::No => None,
            Self::Ahead(QuietInterval { until, .. }) | Self::Runs { until, .. } => Some(*until),
        }
    }

    /// What an exchange on the network's channel is bound by.
    #[optimize(speed)] pub(crate) const fn ends(&self) -> Ends {
        match self {
            Self::No => Ends::AtAnyTime,
            Self::Ahead(QuietInterval { from, .. }) => Ends::By(*from),
            Self::Runs { .. } => Ends::BeforeItBegins,
        }
    }

    /// The same on the channel `on`: nothing on another network's.
    pub(crate) fn ends_on(&self, on: Channel) -> Ends {
        match self {
            Self::Ahead(QuietInterval { on: its, .. }) | Self::Runs { on: its, .. }
                if on.carries(its.primary()) =>
            {
                self.ends()
            }
            Self::No | Self::Ahead(_) | Self::Runs { .. } => Ends::AtAnyTime,
        }
    }
}

/// By when an exchange that begins now has to end, its protection and its answer counted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ends {
    AtAnyTime,
    /// By this instant. Once it came nothing begins.
    By(Instant),
    /// None begins.
    BeforeItBegins,
}

impl Ends {
    /// The longest exchange that may begin at `now`; `None`: any may. A chain is given no less than
    /// one TU to wait for the air, so that much is not the exchange's.
    #[optimize(speed)] pub(crate) fn longest(self, now: Instant) -> Option<Duration> {
        match self {
            Self::AtAnyTime => None,
            Self::BeforeItBegins => Some(Duration::ZERO),
            Self::By(instant) => Some(
                instant
                    .saturating_duration_since(now)
                    .saturating_sub(TimeUnits::new(1).span()),
            ),
        }
    }

    /// How long a chain that is given to the port at `now` may wait for the air, where what it puts on
    /// it lasts `exchange`, when that is known. `None`: it does not begin before this.
    #[optimize(speed)] pub(crate) fn waits(
        self,
        now: Instant,
        exchange: impl FnOnce() -> Option<Duration>,
    ) -> Option<RemainingLifetime> {
        match self {
            Self::AtAnyTime => Some(RemainingLifetime::ANY),
            Self::BeforeItBegins => None,
            Self::By(instant) => RemainingLifetime::within(
                instant
                    .saturating_duration_since(now)
                    .checked_sub(exchange()?)?,
            ),
        }
    }
}

#[cfg(test)]
mod tests;
