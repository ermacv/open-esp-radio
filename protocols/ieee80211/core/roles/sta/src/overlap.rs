//! The search for networks that overlap a BSS of 40 MHz in the 2.4 GHz band, a duty of a station's link
//! (IEEE Std 802.11-2024, 11.15.5 and 11.15.12): what was heard, when the next channel is visited, and when
//! the access point is told.
//!
//! One search lasts the whole interval that the access point gives, and its visits are spread evenly over
//! it, each of them one absence of the radio. The machine makes the visits and sends the report; nothing
//! here knows of either.
//!
//! What the access point asks comes in a beacon, which anybody can send. So the absences have a pace of
//! their own ([`PACE`]): what has no room at that pace is not looked at, and what was heard is reported.

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::Set;
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_wire::channel::{Band, Channel, Ghz2_4Primary};
use oer_protocols_ieee80211_wire::channel_switch::{OperatingClass, OperatingClassSaid};
use oer_protocols_ieee80211_wire::coexistence::{
    BssCoexistence, Coexistence, FortyMhzAround, HtSaid, HtWidth, IntolerantChannels,
    OverlapScanParameters, ScanTimes,
};

/// From the beginning of one absence to the next one's at the least: one of 35 ms takes 8.75 % of the time.
const PACE: Duration = Duration::from_millis(400);

/// The operating classes that a report names, beside the unknown one.
const NAMED: usize = 3;

/// Octets of the longest report's Action field.
pub(crate) const REPORT_CAPACITY: usize = Coexistence::capacity::<{ NAMED + 1 }>();

/// Who stands against 40 MHz, as far as was heard since the last report.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Heard {
    /// The channels of the BSSs without HT that name no class, or one that found no room in `named`: such a
    /// BSS is reported all the same, and its class is not.
    unknown: Set<Ghz2_4Primary>,
    named: heapless::Vec<IntolerantChannels, NAMED>,
    /// Somebody wants no 40 MHz around it.
    intolerant: bool,
}

impl Heard {
    fn is_empty(&self) -> bool {
        // A class has its place with its first channel.
        self.unknown.is_empty() && self.named.is_empty() && !self.intolerant
    }

    /// A BSS without HT is on `channel`, and says that its class is `class`.
    fn without_ht(&mut self, channel: Ghz2_4Primary, class: OperatingClass) {
        let row = self.named.iter_mut().find(|row| row.class == class);
        if class == OperatingClass::UNKNOWN {
            self.unknown = self.unknown.union(channel.set());
        } else if let Some(row) = row {
            row.channels = row.channels.union(channel.set());
        } else {
            let channels = channel.set();
            let row = IntolerantChannels { class, channels };
            if self.named.push(row).is_err() {
                self.unknown = self.unknown.union(channels);
            }
        }
    }

    /// Its Action field in the front of `out`.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.15.12 (the four steps of the frame's making).
    pub(crate) fn encode<'o>(&self, out: &'o mut [u8; REPORT_CAPACITY]) -> Option<&'o [u8]> {
        let unknown = IntolerantChannels {
            class: OperatingClass::UNKNOWN,
            channels: self.unknown,
        };
        Coexistence::NOTHING
            .with_twenty_mhz_request(self.intolerant)
            .encode_action(
                core::iter::once(unknown).chain(self.named.iter().copied()),
                out,
            )
            .map(|action| &*action)
    }
}

/// What the station owes its access point of what it heard.
enum Report {
    Nothing,
    Owed(Heard),
}

/// The duty of a link.
pub(crate) enum Overlaps {
    /// The link has none, by the last beacon.
    None,
    Looks(Looks),
}

/// A search that goes on.
pub(crate) struct Looks {
    begins: Instant,
    parameters: OverlapScanParameters,
    /// How many of its visits were made whole.
    made: u64,
    /// When the next one is.
    due: Instant,
    /// No absence of the search begins before this.
    free: Instant,
    heard: Heard,
    report: Report,
}

/// Who sent a 20/40 BSS Coexistence Management frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum From {
    /// The one of the station's link.
    AccessPoint,
    Another,
}

/// How a visit came to its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Visited {
    Whole,
    /// The radio did not go there, and the visit is made at the next time.
    Cancelled,
}

impl Overlaps {
    /// What the network's own beacon `says` at `now`, of a link on `home` whose station said of itself in its
    /// association that it is as wide as `own`.
    ///
    /// The duty is there for as long as the access point is able of 40 MHz, whatever width it runs at now:
    /// one that narrowed for our report widens again once none came for so many intervals (11.15.12).
    pub(crate) fn beacon(
        &mut self,
        now: Instant,
        says: &BssCoexistence,
        (home, own): (Channel, HtWidth),
    ) {
        // DEPARTURE: IEEE Std 802.11-2024, 11.15.5, asks for the search of every station that is able of
        // 40 MHz, of whatever access point able of it. We search only where the access point says that it
        // takes the reports: nobody may send one to who does not (11.16), so nobody would read what was
        // found. The owner's word, 2026-12-26.
        let able = matches!(
            says.ht,
            HtSaid::Has {
                able: HtWidth::Mhz40,
                ..
            }
        );
        let duty =
            home.band() == Band::Ghz2_4 && own == HtWidth::Mhz40 && able && says.takes_reports;
        if !duty {
            *self = Self::None;
            return;
        }
        match self {
            Self::None => {
                // The first absence leaves the new link its first moments.
                let first = now.saturating_add(PACE);
                *self = Self::Looks(Looks {
                    begins: now,
                    parameters: says.parameters.unwrap_or(OverlapScanParameters::DEFAULT),
                    made: 0,
                    due: first,
                    free: first,
                    heard: Heard::default(),
                    report: Report::Nothing,
                });
            }
            Self::Looks(looks) => {
                if let Some(parameters) = says.parameters
                    && parameters != looks.parameters
                {
                    looks.parameters = parameters;
                    looks.due = now.max(looks.free);
                }
            }
        }
    }

    /// A frame that names another BSS, heard on the channel `on`, `says` this. Of `configured` are the
    /// channels that the station may name.
    ///
    /// A report has only channels that the domain and the network's Country element allow (9.4.2.56), and
    /// the configured ones are the domain's. A number that a beacon says is anybody's word.
    pub(crate) fn hears(
        &mut self,
        says: &BssCoexistence,
        on: Channel,
        configured: Set<Ghz2_4Primary>,
    ) {
        let Self::Looks(looks) = self else {
            return;
        };
        if on.band() != Band::Ghz2_4 {
            return;
        }
        // DEPARTURE: IEEE Std 802.11-2024, 11.15.12, TE-A counts Beacons without HT Capabilities alone. A
        // Probe Response without them counts here as a Beacon does: the search asks by Probe Requests, and
        // a visit is too short to wait for a beacon. It is of the same BSS and says the same of it. A
        // network that hides its name does not answer such a request: this search does not hear it but by
        // a beacon that falls into a visit. The owner's word, 2026-12-28.
        match says.ht {
            HtSaid::Nothing => {
                let class = match says.class {
                    OperatingClassSaid::Nothing => OperatingClass::UNKNOWN,
                    OperatingClassSaid::Operates(class) => class,
                };
                if let Some(channel) = says.channel.or_else(|| Ghz2_4Primary::new(on.number()))
                    && configured.contains(channel)
                {
                    looks.heard.without_ht(channel, class);
                }
            }
            HtSaid::Has {
                around: FortyMhzAround::Intolerant,
                ..
            } => looks.heard.intolerant = true,
            HtSaid::Has {
                around: FortyMhzAround::Allowed,
                ..
            } => {}
        }
    }

    /// A 20/40 BSS Coexistence Management frame came to the station `from` there.
    pub(crate) fn managed(&mut self, says: Coexistence, from: From) {
        if let Self::Looks(looks) = self {
            looks.heard.intolerant |= says.forty_mhz_intolerant();
            // It is answered at once, also with nothing found (11.15.12).
            if from == From::AccessPoint && says.information_request() {
                looks.owes_report();
            }
        }
    }

    /// The report that is owed.
    pub(crate) const fn report(&self) -> Option<&Heard> {
        match self {
            Self::Looks(Looks {
                report: Report::Owed(heard),
                ..
            }) => Some(heard),
            Self::None | Self::Looks(_) => None,
        }
    }

    /// It went, or there is no way to make it. It is not said again: the next search hears whoever is there
    /// still.
    pub(crate) fn reported(&mut self) {
        if let Self::Looks(looks) = self {
            looks.report = Report::Nothing;
        }
    }

    /// When the station is next to be asked, while it makes no visit.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        match self {
            Self::None => None,
            Self::Looks(looks) => Some(looks.due.earlier(looks.ends())),
        }
    }

    /// It is `now`, and no visit is under way: a search whose interval is over gives way to the next one, and
    /// what it heard is owed.
    pub(crate) fn turn(&mut self, now: Instant) {
        if let Self::Looks(looks) = self
            && !now.is_before(looks.ends())
        {
            looks.next(now, looks.ends());
        }
    }

    /// The channel of `others` that is to be visited at `now`, where one is, by a radio whose absences
    /// listen for `longest`. It is asked behind [`Self::turn`].
    pub(crate) fn visit<C: InstanceChannel>(
        &mut self,
        now: Instant,
        others: impl Iterator<Item = C> + Clone,
        longest: NonZeroDuration,
    ) -> Option<C> {
        let Self::Looks(looks) = self else {
            return None;
        };
        if now.is_before(looks.due) {
            return None;
        }
        let plan = Plan::new(looks.parameters, others.clone(), longest);
        let Some(channel) = plan.channel(looks.made, others) else {
            // Each was visited: only the end is left.
            looks.due = looks.ends();
            return None;
        };
        let slot = looks
            .parameters
            .interval()
            .as_micros()
            .checked_div(plan.visits())
            .map_or(PACE, Duration::from_micros);
        let next = slot.saturating_mul(looks.made.saturating_add(1));
        looks.free = now.saturating_add(PACE);
        looks.due = looks.begins.saturating_add(next).max(looks.free);
        Some(channel)
    }

    /// The absence of a visit began at `now`. It may have waited for its beginning, and the pace is from
    /// there.
    pub(crate) fn began(&mut self, now: Instant) {
        if let Self::Looks(looks) = self {
            looks.free = now.saturating_add(PACE);
            looks.due = looks.due.max(looks.free);
        }
    }

    pub(crate) fn visited(&mut self, visited: Visited) {
        if let (Self::Looks(looks), Visited::Whole) = (self, visited) {
            looks.made = looks.made.saturating_add(1);
        }
    }
}

impl Looks {
    fn ends(&self) -> Instant {
        self.begins.saturating_add(self.parameters.interval())
    }

    /// The search is over at `ends`, or was some time before `now`: who was heard is reported, and the next
    /// one begins.
    fn next(&mut self, now: Instant, ends: Instant) {
        if !self.heard.is_empty() {
            self.owes_report();
        }
        // One that is late by a whole search begins now.
        let again = ends.saturating_add(self.parameters.interval());
        self.begins = if now.is_before(again) { ends } else { now };
        self.made = 0;
        self.due = self.free.max(self.begins);
    }

    /// What was heard is to be said. While an earlier report waits to go, it is kept for the next.
    fn owes_report(&mut self) {
        if let Report::Nothing = self.report {
            self.report = Report::Owed(core::mem::take(&mut self.heard));
        }
    }
}

/// So many channels, each visited so many times.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Share {
    channels: u64,
    times: u64,
}

/// The visits of one search: every channel once, then every one again, so that a search that is cut short
/// left none out for another. Those that need fewer visits are done with first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Plan {
    asks: Share,
    listens: Share,
}

impl Plan {
    fn new<C: InstanceChannel>(
        parameters: OverlapScanParameters,
        others: impl Iterator<Item = C>,
        longest: NonZeroDuration,
    ) -> Self {
        // DEPARTURE: IEEE Std 802.11-2024, 11.15.5, asks that a stretch on a channel last no less than the
        // access point's dwell: 20 TU by listening, where it says nothing else. An absence is 35 ms at the
        // most and leaves 10.6 ms of it to listen, so a stretch is as long as an absence holds where the
        // dwell is longer: on a channel where the domain forbids to ask, and for an access point that asks
        // for more. The time on a channel in all is kept. The owner's word, 2026-12-28.
        let times = |times: ScanTimes| {
            let dwell = times.dwell.span().lesser(longest.get());
            NonZeroDuration::new(dwell).map_or(1, |stretch| times.total.span().covering(stretch))
        };
        let (mut asks, mut listens) = (0_u64, 0_u64);
        for channel in others {
            let count = match channel.active() {
                Some(_) => &mut asks,
                None => &mut listens,
            };
            *count = count.saturating_add(1);
        }
        Self {
            asks: Share {
                channels: asks,
                times: times(parameters.active()),
            },
            listens: Share {
                channels: listens,
                times: times(parameters.passive()),
            },
        }
    }

    const fn visits(self) -> u64 {
        self.asks
            .channels
            .saturating_mul(self.asks.times)
            .saturating_add(self.listens.channels.saturating_mul(self.listens.times))
    }

    /// The channel of the visit behind `made` others; `None` behind the last.
    fn channel<C: InstanceChannel>(
        self,
        made: u64,
        mut others: impl Iterator<Item = C>,
    ) -> Option<C> {
        let every = self.asks.channels.saturating_add(self.listens.channels);
        let (asks_longer, longer) = if self.asks.times > self.listens.times {
            (true, self.asks)
        } else {
            (false, self.listens)
        };
        let together = self
            .asks
            .times
            .min(self.listens.times)
            .saturating_mul(every);
        match made.checked_sub(together) {
            None => others.nth(place(made, every)?),
            Some(_) if made >= self.visits() => None,
            Some(behind) => others
                .filter(|channel| channel.active().is_some() == asks_longer)
                .nth(place(behind, longer.channels)?),
        }
    }
}

/// The place of the visit `made` in a round of `channels`.
fn place(made: u64, channels: u64) -> Option<usize> {
    usize::try_from(made.checked_rem(channels)?).ok()
}

#[cfg(test)]
mod tests;
