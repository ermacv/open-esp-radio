//! The intervals in which the station's network is silent, as its beacons say (IEEE Std 802.11-2024,
//! 11.8.3): which is next on the station's clock, and for how long one is believed.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::phy::PhyRate;
use oer_protocols_ieee80211_wire::station_beacon::StaBeaconFrame;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, Tbtt, TimeUnits, TsfInstant};

/// How many elements of a beacon are kept: a fifth says nothing.
const ELEMENTS: usize = 4;

/// How long one interval is at the most that an open beacon says: a longer one holds for the first so much.
///
/// DEPARTURE: IEEE Std 802.11-2024, 11.8.3: every exchange of a station ends before a quiet interval begins
/// and its NAV is set for the whole of it ("shall"). Where the network's beacons are not protected we are
/// silent for the first 100 TU of a longer one, and send then. An open beacon is anybody's, and by one a
/// station is silent for up to 65 535 TU, 67 s: B. Könings and others, "Channel Switch and Quiet Attack",
/// IEEE LCN 2009. 100 TU are the usual beacon interval, and the `ath` driver of FreeBSD keeps no interval of a
/// beacon interval or more. Protected beacons are the network's own, and hold as they say. The owner's word,
/// 2027-01-01.
pub(super) const LONGEST_OPEN: TimeUnits = TimeUnits::new(100);

/// What is kept in hand at either side of an interval: a beacon is read behind its moment on the air, and the
/// clocks part by 0.4 ms in ten seconds at 20 ppm each.
const IN_HAND: Duration = TimeUnits::new(1).span();

/// How long the truest moment of a beacon is believed at the least, and twice that at the most.
const TRUE_FOR: Duration = Duration::from_secs(5);

/// How much later than its time a beacon is read at the most: one that is later says that the network has
/// another clock.
const LATE: Duration = Duration::from_millis(100);

/// A moment of the network's clock, and when it was on ours.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Moment {
    said: TsfInstant,
    came: Instant,
}

impl Moment {
    /// When `tsf` is on our clock.
    const fn ours(self, tsf: TsfInstant) -> Instant {
        match tsf.checked_duration_since(self.said) {
            Some(ahead) => self
                .came
                .saturating_add(Duration::from_micros(ahead.as_micros())),
            None => {
                let behind = self.said.as_micros().saturating_sub(tsf.as_micros());
                Instant::from_micros(self.came.as_micros().saturating_sub(behind))
            }
        }
    }

    /// What the network's clock is at `now`.
    const fn theirs(self, now: Instant) -> TsfInstant {
        let ahead = now.saturating_duration_since(self.came).as_micros();
        let behind = self.came.saturating_duration_since(now).as_micros();
        let said = self.said.as_micros().saturating_add(ahead);
        TsfInstant::from_micros(said.saturating_sub(behind))
    }

    /// The truer of the two: each was read behind its time, and the one that was less is nearer to it.
    fn truer(self, other: Self) -> Self {
        if other.came < self.ours(other.said) {
            other
        } else {
            self
        }
    }
}

/// The network's clock beside ours. A beacon says its own time, so how late it went says nothing; how late
/// it was read is never before its time. So of the beacons of the last seconds the one that came earliest
/// against its word is believed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct NetworkClock {
    truest: Moment,
    /// The same of those since then, which takes its place.
    next: Moment,
    since: Instant,
}

impl NetworkClock {
    /// Of a beacon which said `said`, and the last octet of whose Timestamp was `tail` before its end, read at
    /// `now`, and of what was known `before`.
    pub(super) fn heard(
        before: Option<Self>,
        said: TsfInstant,
        tail: Duration,
        now: Instant,
    ) -> Self {
        let came = Instant::from_micros(now.as_micros().saturating_sub(tail.as_micros()));
        let moment = Moment { said, came };
        let anew = Self {
            truest: moment,
            next: moment,
            since: now,
        };
        let Some(before) = before else {
            return anew;
        };
        let known_for = now.saturating_duration_since(before.since);
        if came > before.truest.ours(said).saturating_add(LATE)
            || known_for > TRUE_FOR.saturating_mul(2)
        {
            return anew;
        }
        let next = before.next.truer(moment);
        if known_for < TRUE_FOR {
            return Self {
                truest: before.truest.truer(moment),
                next,
                ..before
            };
        }
        Self {
            truest: next,
            next: moment,
            since: now,
        }
    }

    /// When the network's `tsf` is on our clock.
    pub(super) const fn ours(&self, tsf: TsfInstant) -> Instant {
        self.truest.ours(tsf)
    }

    /// The network's time at `now`.
    pub(super) const fn time(&self, now: Instant) -> TsfInstant {
        self.truest.theirs(now)
    }
}

/// How long a frame of `octets`, its FCS left out, is on the air at `rate` behind the beginning of its
/// Timestamp; nothing where the port does not say at which rate it came.
pub(super) fn behind_the_timestamp(rate: Option<PhyRate>, octets: usize) -> Duration {
    const HEADER: PsduOctets = PsduOctets::new(24);
    const FCS: usize = 4;
    let whole = u32::try_from(octets.saturating_add(FCS)).map(PsduOctets::new);
    rate.zip(whole.ok())
        .and_then(|(rate, whole)| {
            let header = rate.max_ppdu_duration(HEADER)?;
            rate.max_ppdu_duration(whole)?.checked_sub(header)
        })
        .unwrap_or(Duration::ZERO)
}

/// The intervals of one element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Intervals {
    first: TsfInstant,
    /// So many beacon intervals lie between two; `None`: there is one.
    every: Option<NonZeroU8>,
    lasts: TimeUnits,
}

impl Intervals {
    /// The first one that is not over at `at`, of a network whose beacons go every `beacons`: its beginning
    /// and its end.
    fn next(&self, at: TsfInstant, beacons: BeaconInterval) -> Option<(TsfInstant, TsfInstant)> {
        let over = self.first.checked_add(self.lasts.span())?;
        if at < over {
            return Some((self.first, over));
        }
        let every = beacons.span().checked_mul(self.every?.get().into())?;
        let gone = at.checked_duration_since(over)?.as_micros();
        let begun = gone.checked_div(every.as_micros())?.saturating_add(1);
        let from = self.first.checked_add(every.checked_mul(begun)?)?;
        Some((from, from.checked_add(self.lasts.span())?))
    }
}

/// Whether anybody can have said so.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Said {
    /// By an open beacon.
    #[default]
    Openly,
    /// The beacons are protected.
    Proven,
}

/// What the last beacon says: the intervals to come.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Schedule {
    /// The one that begins before the next beacon's time, as an earlier beacon said it.
    stands: Option<(TsfInstant, TsfInstant)>,
    intervals: heapless::Vec<Intervals, ELEMENTS>,
    /// How far between two beacon times; `None` before the first beacon, which has no interval.
    beacons: Option<BeaconInterval>,
    /// An open one silences for [`LONGEST_OPEN`] in one go at the most.
    said: Said,
}

impl Schedule {
    /// That of `beacon`, where the one `before` it said this.
    ///
    /// **What begins before the next beacon's time stands as it was said before.** A beacon counts the beacon
    /// times until an interval, from one on (IEEE Std 802.11-2024, 9.4.2.21: zero is reserved), so it has no
    /// word for one that begins behind itself, and is heard before that. To discard it with the earlier
    /// beacon's other intervals, by the letter of 11.8.3, would leave no interval that is kept but one whose
    /// own beacon is lost.
    fn of(beacon: &StaBeaconFrame<'_>, said: Said, before: &Self) -> Self {
        let (time, interval) = (beacon.observation.timestamp, beacon.observation.interval);
        let quiets = beacon.quiets().filter_map(|quiet| {
            Some(Intervals {
                first: quiet.begins(time, interval)?,
                every: quiet.every(),
                lasts: match said {
                    Said::Openly => quiet.lasts().min(LONGEST_OPEN),
                    Said::Proven => quiet.lasts(),
                },
            })
        });
        let next_beacon = Tbtt::last(interval, time).next().at(interval);
        Self {
            stands: before
                .next(time)
                .filter(|(from, _)| next_beacon.is_some_and(|next| *from < next)),
            intervals: quiets.take(ELEMENTS).collect(),
            beacons: Some(interval),
            said,
        }
    }

    /// The next time in which the network is silent, or is now at `at`: of intervals that touch one.
    fn next(&self, at: TsfInstant) -> Option<(TsfInstant, TsfInstant)> {
        let beacons = self.beacons?;
        let each = |at| {
            let stands = self.stands.filter(|(_, until)| at < *until);
            let said = self.intervals.iter();
            stands
                .into_iter()
                .chain(said.filter_map(move |intervals| intervals.next(at, beacons)))
        };
        let (from, mut until) = each(at).min()?;
        // An endless row of them is told in parts.
        for _ in 0..ELEMENTS {
            let touching = each(until).filter(|(begins, _)| *begins <= until);
            until = touching.map(|(_, over)| over).fold(until, TsfInstant::max);
        }
        let longest = match self.said {
            Said::Openly => from.checked_add(LONGEST_OPEN.span()),
            Said::Proven => None,
        };
        Some((from, longest.map_or(until, |longest| until.min(longest))))
    }
}

/// A time in which the station says nothing, on its own clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Silence {
    pub(super) from: Instant,
    pub(super) until: Instant,
}

impl Silence {
    fn lasts(&self) -> Duration {
        self.until.saturating_duration_since(self.from)
    }
}

/// Of which silence the engine knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Knows {
    Nothing,
    /// The next one, which has not begun.
    Ahead(Silence),
    /// The one that runs. It goes on to its end, whatever the beacons within it say: a network whose last
    /// interval runs says nothing of it.
    Runs(Silence),
    /// One that holds no more.
    Void,
}

/// What the engine is to be told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Owes {
    /// Nothing else than it knows.
    Nothing,
    /// This is the next silence.
    Next(Silence),
    /// There is none any more.
    NoneAhead,
}

/// Whether the link's network has its channel silent, as an application is told. It is told of a silence that
/// is longer than an open beacon can ask for; a shorter one it would take for a busy channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AirStands {
    /// What the station has goes.
    Open,
    /// The link stands, and the access point has all of its stations silent until then: what the station has
    /// waits.
    SilentUntil(Instant),
}

/// The silences of a link's network.
pub(super) struct Quiets {
    schedule: Schedule,
    knows: Knows,
    /// What the application was told last.
    told: AirStands,
}

impl Quiets {
    pub(super) const NONE: Self = Self {
        schedule: Schedule {
            stands: None,
            intervals: heapless::Vec::new(),
            beacons: None,
            said: Said::Openly,
        },
        knows: Knows::Nothing,
        told: AirStands::Open,
    };

    /// A beacon says all that is to come behind the next one ([`Schedule::of`]).
    pub(super) fn said(&mut self, beacon: &StaBeaconFrame<'_>, said: Said) {
        self.schedule = Schedule::of(beacon, said, &self.schedule);
    }

    /// The station went to another channel, which nothing was said of.
    pub(super) fn left(&mut self) {
        self.schedule = Schedule::default();
        if self.knows != Knows::Nothing {
            self.knows = Knows::Void;
        }
    }

    /// Whether one runs, as of the last [`Self::passes`].
    pub(super) const fn runs(&self) -> bool {
        matches!(self.knows, Knows::Runs(_))
    }

    /// It is `now`: how long the silence lasted that is over.
    pub(super) fn passes(&mut self, now: Instant) -> Option<Duration> {
        if let Knows::Ahead(silence) = self.knows
            && silence.from <= now
        {
            self.knows = Knows::Runs(silence);
        }
        let (Knows::Ahead(silence) | Knows::Runs(silence)) = self.knows else {
            return None;
        };
        (silence.until <= now).then(|| {
            self.knows = Knows::Nothing;
            silence.lasts()
        })
    }

    /// What the engine is to be told at `now` by the network's `clock`. [`Self::knows`] is told once it was.
    pub(super) fn owes(&self, clock: Option<&NetworkClock>, now: Instant) -> Owes {
        if let Knows::Runs(_) = self.knows {
            return Owes::Nothing;
        }
        let next = clock.and_then(|clock| {
            let (from, until) = self.schedule.next(clock.time(now))?;
            let from = clock.truest.ours(from).as_micros();
            Some(Silence {
                from: Instant::from_micros(from.saturating_sub(IN_HAND.as_micros())),
                until: clock.truest.ours(until).saturating_add(IN_HAND),
            })
        });
        match (next, self.knows) {
            (Some(next), Knows::Ahead(known)) if next == known => Owes::Nothing,
            (Some(next), _) => Owes::Next(next),
            (None, Knows::Nothing) => Owes::Nothing,
            (None, _) => Owes::NoneAhead,
        }
    }

    /// The engine was told so.
    pub(super) const fn knows(&mut self, next: Option<Silence>) {
        self.knows = match next {
            Some(silence) => Knows::Ahead(silence),
            None => Knows::Nothing,
        };
    }

    /// When something changes by itself.
    pub(super) const fn deadline(&self) -> Option<Instant> {
        match self.knows {
            Knows::Nothing | Knows::Void => None,
            Knows::Ahead(silence) => Some(silence.from),
            Knows::Runs(silence) => Some(silence.until),
        }
    }

    /// How the channel stands, where the application was told otherwise last.
    pub(super) fn news(&mut self) -> Option<AirStands> {
        let long = IN_HAND
            .saturating_mul(2)
            .saturating_add(LONGEST_OPEN.span());
        let stands = match self.knows {
            Knows::Runs(silence) if long < silence.lasts() => AirStands::SilentUntil(silence.until),
            Knows::Nothing | Knows::Void | Knows::Ahead(_) | Knows::Runs(_) => AirStands::Open,
        };
        let news = stands != self.told;
        self.told = stands;
        news.then_some(stands)
    }
}

#[cfg(test)]
mod tests;
