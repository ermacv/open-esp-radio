//! The sleep of a connected station's radio between the beacons that it wakes for: where it is, when it may sleep and
//! until when.
//!
//! ```text
//! Awake -> Settles -> says Away -> Lingers -> Sleeps -> Listens -> Sleeps ...
//!                                                          |-> Group -> Sleeps
//!                     says Home  <- whatever keeps the station awake, from each of them
//! ```
//!
//! From the word that it sleeps to the word that it is home the access point keeps what it has for the station, and nothing
//! of the station's goes. A wake for a beacon is no end of that: it sleeps on behind the beacon, and says nothing.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::management::{KeepAlive, MaxIdlePeriod};
use oer_protocols_ieee80211_wire::multiple_bssid::ProfileDtim;
use oer_protocols_ieee80211_wire::station_beacon::{BufferedTraffic, StaBeaconFrame};
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, Tbtt};

use super::quiet::NetworkClock;
use crate::power_save::NullOutcome;
use crate::request::{PowerSave, Sleeps, StationListenInterval, Wakes};

/// What keeps a station awake. [`Awake`] names all that do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum KeepsAwake {
    /// Its application has it awake.
    Mode,
    /// Its link does not stand yet, or its access point is asked whether it is there.
    Link,
    /// No beacon with a TIM was read since the link stands, or since one was missed: nobody knows the next DTIM.
    NoTim,
    /// A handshake of keys goes on, or keys wait for their turn.
    Keys,
    /// An SA Query goes on, or is to be answered. It sends its Requests, as it does not through a sleep.
    SaQuery,
    /// A transmit agreement is negotiated, or ends.
    Agreement,
    /// The access point asked for something and has no answer.
    Answer,
    /// A frame of the station's, or its word where it is, is on its way or owed.
    Frame,
    /// It visits other channels, or is about to.
    Visit,
    /// Its network goes to another channel or widens, or asked its stations to rest until then.
    Moves,
    /// A quiet interval of the network's is ahead or runs.
    Quiet,
    /// The lease of its channel does not run, or was given back.
    NotThere,
    /// An access point of ours runs beside it, or is on its way up or down: its clients send as they like.
    AccessPoint,
    /// The port moves, or is to.
    PortMoves,
}

/// All that keeps a station awake, at the least one thing.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Awake(u16);

impl Awake {
    const EACH: [KeepsAwake; 14] = [
        KeepsAwake::Mode,
        KeepsAwake::Link,
        KeepsAwake::NoTim,
        KeepsAwake::Keys,
        KeepsAwake::SaQuery,
        KeepsAwake::Agreement,
        KeepsAwake::Answer,
        KeepsAwake::Frame,
        KeepsAwake::Visit,
        KeepsAwake::Moves,
        KeepsAwake::Quiet,
        KeepsAwake::NotThere,
        KeepsAwake::AccessPoint,
        KeepsAwake::PortMoves,
    ];

    pub(super) const MODE: Self = Self(Self::bit(KeepsAwake::Mode));

    const fn bit(what: KeepsAwake) -> u16 {
        1_u16.wrapping_shl(what as u32)
    }

    /// The causes that hold, `None` for each that does not; `None`: nothing does.
    pub(super) fn of(causes: impl IntoIterator<Item = Option<KeepsAwake>>) -> Option<Self> {
        let held = causes.into_iter().flatten();
        let all = held.fold(0, |all, what| all | Self::bit(what));
        (all != 0).then_some(Self(all))
    }

    /// Whether `what` is among them.
    pub const fn has(self, what: KeepsAwake) -> bool {
        self.0 & Self::bit(what) != 0
    }
}

impl core::fmt::Debug for Awake {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let all = Self::EACH.into_iter().filter(|what| self.has(*what));
        formatter.debug_set().entries(all).finish()
    }
}

/// A beacon that did not come while the station waited for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MissedBeacon {
    /// The radio heard from its time on: the air lost it, or the access point did not send it.
    Lost,
    /// The radio was not awake by its time: the lead is too short for how long the way back takes.
    Late,
}

/// What the last TIM said, and of which beacon it was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Tim {
    at: Tbtt,
    beacons: BeaconInterval,
    /// How many beacons behind it the next DTIM is, a whole period behind one.
    next_dtim: NonZeroU8,
    period: NonZeroU8,
}

impl Tim {
    fn of(beacon: &StaBeaconFrame<'_>) -> Option<Self> {
        let ProfileDtim { period, count } = beacon.observation.tim?.dtim?;
        let period = NonZeroU8::new(period)?;
        let beacons = beacon.observation.interval;
        Some(Self {
            at: Tbtt::last(beacons, beacon.observation.timestamp),
            beacons,
            next_dtim: NonZeroU8::new(count).unwrap_or(period),
            period,
        })
    }

    /// How many beacons behind it the one is that the station wakes for, which was awake for the one `behind` it.
    ///
    /// **The listen interval is rounded down to a DTIM** and is itself where no DTIM lies within it: a station is awake no
    /// later than one listen interval behind the last beacon that it was awake for (IEEE Std 802.11-2024, 11.2.3.7, a)).
    /// The vendor rounds to the nearest DTIM, and so may sleep longer than it announced.
    fn wake(&self, behind: u64, wakes: Wakes, listens: StationListenInterval) -> u64 {
        let (first, period) = (
            u64::from(self.next_dtim.get()),
            u64::from(self.period.get()),
        );
        // The last DTIM that is no later than `limit`, if there is one.
        let last = |limit: u64| {
            let over = limit.checked_sub(first)?;
            let whole = over.saturating_sub(over.checked_rem(period).unwrap_or(0));
            Some(first.saturating_add(whole))
        };
        match wakes {
            Wakes::EachDtim => match last(behind) {
                Some(heard) => heard.saturating_add(period),
                None => first,
            },
            Wakes::EachListenInterval => {
                let limit = behind.saturating_add(u64::from(listens.get()));
                last(limit).filter(|dtim| *dtim > behind).unwrap_or(limit)
            }
        }
    }
}

/// When a station that may sleep is awake again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Until {
    /// The target time of the beacon, on our clock.
    pub(super) beacon: Instant,
    /// When the radio's way back begins.
    pub(super) back: Instant,
}

/// Where the sleep is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Doze {
    /// The access point has the station awake, and nothing of the sleep waits for a time: each turn asks what keeps it.
    Awake,
    /// The same, and it stays awake until then.
    AwakeUntil(Instant),
    /// The engine is to say when the link came to rest.
    Settles,
    /// The word that it sleeps is to go: the first one, or again within the access point's idle period.
    NeedsAway,
    AwaitsAway,
    /// The access point heard it. What was on its way to us comes until then.
    Lingers {
        until: Instant,
    },
    /// The radio is to sleep.
    NeedsSleep,
    /// It does, and the arbiter says when it woke.
    Sleeps {
        until: Until,
        since: Instant,
    },
    /// The radio hears since `open`, and waits for the beacon of this time.
    Listens {
        beacon: Instant,
        open: Instant,
    },
    /// The engine is to say when the frames to the group behind the beacon of `since` are over.
    NeedsGroup {
        since: Instant,
        until: Instant,
    },
    AwaitsGroup {
        until: Instant,
    },
    /// The word that it is home is to go. A radio that sleeps is woken by it.
    NeedsHome,
    AwaitsHome,
}

/// The sleep of a connected station.
pub(super) struct Sleeper {
    pub(super) doze: Doze,
    /// `None`: none was read since the link stands, or since a beacon was missed.
    tim: Option<Tim>,
    /// When the access point heard the station's word last.
    told: Instant,
    word: Word,
}

/// Whether the radio slept behind the last word that the station sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Word {
    JustSaid,
    SleptOn,
}

/// What follows for a station that may sleep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Next {
    Sleeps(Until),
    /// The access point is to hear of it first, or lets it go as idle.
    Says,
    /// The next beacon is not known.
    Unknown,
}

impl Sleeper {
    pub(super) const NEW: Self = Self {
        doze: Doze::Awake,
        tim: None,
        told: Instant::from_micros(0),
        word: Word::SleptOn,
    };

    /// Whether the access point has the station awake, as far as its words went: what it has to send goes as ever.
    pub(super) const fn is_awake(&self) -> bool {
        matches!(self.doze, Doze::Awake | Doze::AwakeUntil(_) | Doze::Settles)
    }

    pub(super) const fn knows_the_dtim(&self) -> bool {
        self.tim.is_some()
    }

    /// What follows at `now` for a station that may sleep, by the last TIM, the network's `clock` and how long its access
    /// point keeps a silent station, `most`.
    ///
    /// **Within half of that time the access point hears of it** (the other half is for a word that is lost): the station
    /// wakes for the last beacon before, though that is none of those that it wakes for, and says its word again behind it.
    /// No word goes twice without a sleep between: where not one beacon lies within that half it sleeps to the next one. Where
    /// a protected frame alone counts a Null says nothing, and the time changes nothing.
    pub(super) fn next(
        &self,
        now: Instant,
        clock: Option<&NetworkClock>,
        (sleeps, listens): (&Sleeps, StationListenInterval),
        most: Option<MaxIdlePeriod>,
    ) -> Next {
        let (Some(tim), Some(clock)) = (self.tim, clock) else {
            return Next::Unknown;
        };
        let number = |at| Tbtt::last(tim.beacons, clock.time(at)).behind(tim.at);
        let time = |behind| Some(clock.ours(tim.at.and(behind).at(tim.beacons)?));
        let behind = number(now);
        let whole = tim.wake(behind, sleeps.wakes, listens);
        let most = most.filter(|most| most.counts == KeepAlive::Any);
        let hears_by = most.map(|most| self.told.saturating_add(most.span().divided::<2>()));
        let last = hears_by.map_or(whole, number).min(whole);
        let wakes = if last > behind {
            last
        } else if self.word == Word::JustSaid {
            behind.saturating_add(1)
        } else {
            return Next::Says;
        };
        let Some(beacon) = time(wakes) else {
            return Next::Unknown;
        };
        // The clocks part meanwhile, by 200 parts in a million at the worst: each is within 100 (IEEE Std 802.11-2024,
        // 11.1.3.9).
        let parts = beacon.saturating_duration_since(now).as_micros() / 5_000;
        let lead = sleeps.ahead.saturating_add(Duration::from_micros(parts));
        let back = beacon.checked_sub(lead).unwrap_or(now);
        Next::Sleeps(Until { beacon, back })
    }

    /// The radio sleeps from `since` on.
    pub(super) const fn sleeps(&mut self, until: Until, since: Instant) {
        self.word = Word::SleptOn;
        self.doze = Doze::Sleeps { until, since };
    }

    /// A beacon of the network was read at `now`, and its target time was `time` on our clock.
    pub(super) fn hears(
        &mut self,
        beacon: &StaBeaconFrame<'_>,
        time: Instant,
        now: Instant,
        sleeps: &PowerSave,
    ) {
        if let Some(tim) = Tim::of(beacon) {
            self.tim = Some(tim);
        }
        let (Doze::Listens { .. } | Doze::Lingers { .. }, PowerSave::Sleeps(sleeps)) =
            (self.doze, sleeps)
        else {
            return;
        };
        let Some(tim) = beacon.observation.tim else {
            return;
        };
        let lingers = matches!(self.doze, Doze::Lingers { until } if now < until);
        self.doze = if tim.unicast == BufferedTraffic::Buffered {
            Doze::NeedsHome
        } else if tim.group == BufferedTraffic::Buffered && sleeps.wakes == Wakes::EachDtim {
            Doze::NeedsGroup {
                since: time,
                until: now.saturating_add(sleeps.times.group),
            }
        } else if lingers {
            self.doze
        } else {
            Doze::NeedsSleep
        };
    }

    /// The beacon that was waited for did not come: the station stays awake until one is read.
    pub(super) fn misses(&mut self, beacon: Instant, open: Instant) -> MissedBeacon {
        self.tim = None;
        self.doze = Doze::NeedsHome;
        if beacon < open {
            MissedBeacon::Late
        } else {
            MissedBeacon::Lost
        }
    }

    /// The access point acknowledged the word that the station sleeps, at `now`; or nobody did.
    pub(super) fn said_away(&mut self, outcome: NullOutcome, now: Instant, sleeps: &PowerSave) {
        self.doze = match sleeps {
            PowerSave::Sleeps(sleeps) if outcome == NullOutcome::Delivered => {
                (self.told, self.word) = (now, Word::JustSaid);
                Doze::Lingers {
                    until: now.saturating_add(sleeps.times.lingers),
                }
            }
            // It may have heard it all the same, so it is told that we are awake; and the next try is behind another
            // beacon, which an access point sends that is there.
            PowerSave::Sleeps(_) | PowerSave::Awake => {
                self.tim = None;
                Doze::NeedsHome
            }
        };
    }

    /// The word that it is home came to its end at `now`. It stays so for as long as an idle link does: what the access
    /// point kept is on its way.
    pub(super) fn said_home(&mut self, now: Instant, sleeps: &PowerSave) {
        let from = match sleeps {
            PowerSave::Sleeps(sleeps) => now.saturating_add(sleeps.times.active),
            PowerSave::Awake => now,
        };
        self.told = now;
        self.doze = Doze::AwakeUntil(from);
    }

    /// When something changes by itself.
    pub(super) const fn deadline(&self, sleeps: &PowerSave) -> Option<Instant> {
        let PowerSave::Sleeps(sleeps) = sleeps else {
            return None;
        };
        match self.doze {
            Doze::AwakeUntil(until) | Doze::Lingers { until } | Doze::AwaitsGroup { until } => {
                Some(until)
            }
            Doze::Listens { beacon, .. } => Some(beacon.saturating_add(sleeps.times.window)),
            Doze::Awake
            | Doze::Settles
            | Doze::NeedsAway
            | Doze::AwaitsAway
            | Doze::NeedsSleep
            | Doze::Sleeps { .. }
            | Doze::NeedsGroup { .. }
            | Doze::NeedsHome
            | Doze::AwaitsHome => None,
        }
    }
}

#[cfg(test)]
mod tests;
