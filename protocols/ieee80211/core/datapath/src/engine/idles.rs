//! When the air of a station's link came to rest, for a station that sleeps: its controller sees no data, and asks
//! ([`StationCommand::Idles`](super::StationCommand::Idles)).

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::RxHead;
use oer_protocols_ieee80211_wire::frame::ManagementSubtype;

use super::station::{IdlesPlace, StationIs, StationLane, TicketOf, kind};
use super::{IndividualAddress, NamedBss};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

/// What a station waits for before its radio sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Idles {
    /// No data of the link's went or came for so long, and none waits. What the sleep is made of is no work: a beacon, our
    /// own Null and its answer, a frame to the group.
    Link(Duration),
    /// The frames to the group that follow the beacon of `since` are over: one said that no more follows, or it is `until`.
    Group { since: Instant, until: Instant },
}

/// What the engine keeps of the air for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LastAir {
    /// The last data of the link, either way.
    work: Option<Instant>,
    /// The last frame to the group that said that no more follows.
    group_over: Option<Instant>,
    said: Said,
}

/// What the access point has the station for, by our last word to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Said {
    Home,
    Away,
    /// The radio slept since.
    SleptSince,
    /// Data to our own address came behind that: an access point that had read the word would keep it (IEEE Std 802.11-2024,
    /// 11.2.3.6), so it has us for awake, and what it sends while we sleep is lost.
    Unread,
}

impl LastAir {
    pub(super) const NONE: Self = Self {
        work: None,
        group_over: None,
        said: Said::Home,
    };

    /// The word goes that the station sleeps or is home.
    pub(super) const fn says(&mut self, is: StationIs) {
        self.said = match is {
            StationIs::Home => Said::Home,
            StationIs::Away => Said::Away,
        };
    }

    /// The gate opens again where the radio slept, or was to.
    pub(super) const fn slept(&mut self) {
        if let Said::Away = self.said {
            self.said = Said::SleptSince;
        }
    }

    /// Whether the access point takes a station for awake that told it that it sleeps.
    pub(super) const fn is_unread(&self) -> bool {
        matches!(self.said, Said::Unread)
    }

    /// Data of the link went, came, or waits.
    pub(super) const fn works(&mut self, now: Instant) {
        self.work = Some(now);
    }

    /// A unit whose head is `head` was read at `now`, in the network `bss`, whatever becomes of it behind this.
    ///
    /// **A frame to the group counts that is dropped later too**, one under a key that is yet to come among them: its
    /// header was heard. It may be data or management, which a DTIM keeps alike (IEEE Std 802.11-2024, 11.2.3.6); a
    /// beacon says nothing of it. Nothing protects the bit: a stranger who sets it costs the station its wait to
    /// [`Idles::Group`]'s `until`, and one who clears it the rest of one DTIM's frames.
    pub(super) fn heard(&mut self, head: &RxHead, bss: Option<&NamedBss>, now: Instant) {
        let (RxHead::Frame(header) | RxHead::Keyless(header)) = head else {
            return;
        };
        if bss.is_none_or(|bss| bss.bssid().get() != header.transmitter) {
            return;
        }
        let control = header.control;
        if IndividualAddress::new(header.receiver).is_some() {
            if control.carries_msdu() {
                self.works(now);
                if let Said::SleptSince = self.said {
                    self.said = Said::Unread;
                }
            }
            return;
        }
        let beacon = control.is_management_frame()
            && control.management_subtype() == ManagementSubtype::Beacon;
        if !beacon && control.more_data() == BufferedTraffic::Clear {
            self.group_over = Some(now);
        }
    }

    /// Whether `of` is so at `now`.
    fn rests(&self, of: Idles, now: Instant) -> bool {
        match of {
            Idles::Link(_) => self.until(of).is_none_or(|until| until <= now),
            Idles::Group { since, until } => {
                until <= now || self.group_over.is_some_and(|over| since <= over)
            }
        }
    }

    /// When `of` is so, where nothing comes.
    fn until(&self, of: Idles) -> Option<Instant> {
        match of {
            Idles::Link(long) => self.work.map(|work| work.saturating_add(long)),
            Idles::Group { until, .. } => Some(until),
        }
    }
}

impl<T, B, K> StationLane<T, B, K> {
    /// The controller waits for `of` from `now` on. What was never at work rests from the question on.
    pub(super) fn idles_ask(&mut self, ticket: TicketOf<kind::Idles, T>, of: Idles, now: Instant) {
        if self.air.work.is_none() {
            self.air.works(now);
        }
        self.idles = IdlesPlace::Waits(ticket, of);
    }

    /// Look at `now` whether what the controller waits for is so; data of the link's `waits` or does not. A pass asks it
    /// behind each section.
    pub(super) fn idles_look(&mut self, waits: BufferedTraffic, now: Instant) {
        self.idles = match core::mem::replace(&mut self.idles, IdlesPlace::Free) {
            IdlesPlace::Waits(ticket, of) => {
                if let (Idles::Link(_), BufferedTraffic::Buffered) = (of, waits) {
                    self.air.works(now);
                }
                if self.air.rests(of, now) {
                    IdlesPlace::Over(ticket)
                } else {
                    IdlesPlace::Waits(ticket, of)
                }
            }
            place @ (IdlesPlace::Free | IdlesPlace::Over(_)) => place,
        };
    }

    /// When it is to be looked at though nothing comes.
    pub(super) fn idles_until(&self) -> Option<Instant> {
        match &self.idles {
            IdlesPlace::Waits(_, of) => self.air.until(*of),
            IdlesPlace::Free | IdlesPlace::Over(_) => None,
        }
    }
}
