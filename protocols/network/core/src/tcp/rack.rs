//! What is lost, told by when it went: a segment that went before one that
//! arrived, and is not there a little later; and a probe behind the last
//! segment, when nothing would tell of it.
//!
//! SOURCE: RFC 8985 (RACK-TLP), whose steps are named where they are taken.
//!
//! The peer has selective acknowledgements (4, requirement 1). Its timer is
//! the connection's one ([`super::sending`]).

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_wire::tcp::{SackBlock, SequenceNumber, Span, Way};

use crate::tcp::flight::{Delivered, Fate, FlightView, Times};
use crate::tcp::rto::Rto;
use crate::tcp::{later, span};

/// SOURCE: RFC 8985, 6.2, step 4: after so many recoveries without a
/// duplicate the reordering window is what it began as.
const PERSISTS: u8 = 16;
/// SOURCE: RFC 5681, 3.2: DupThresh.
pub(crate) const COPIES: u16 = 3;
/// How long the least round trip is believed: 6.2, step 1 asks for a window
/// of time and names none; Linux 6.12 has 300 s (`tcp_min_rtt_wlen`).
const LEAST_FOR: Duration = Duration::from_secs(300);
/// SOURCE: RFC 8985, 7.2: the probe's timeout before a round trip is known.
const PROBE_UNMEASURED: Duration = Duration::from_secs(1);
/// TLP.max_ack_delay, for a lone segment, whose acknowledgement a peer may
/// delay: 7.2 leaves it to the implementation; Linux 6.12 adds its least
/// retransmission timeout, 200 ms (`tcp_schedule_loss_probe`).
const LONE_WAITS: Duration = Duration::from_millis(200);

/// What one connection knows of its path's order and time.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Rack {
    newest: Newest,
    /// RACK.min_RTT.
    least: Least,
    /// RACK.fack: past the highest number that is with the peer.
    forward: SequenceNumber,
    order: Order,
    /// RACK.reo_wnd_mult: quarters of the least round trip.
    quarters: u8,
    /// RACK.reo_wnd_persist: recoveries before that is one again.
    persists: u8,
    /// RACK.dsack_round.
    round: Round,
    probe: Probe,
}

/// RACK.segment: of those with the peer, the one that went last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Newest {
    None,
    Went {
        at: Instant,
        end: SequenceNumber,
        /// RACK.rtt, and when it was told: it is of the segment that went last
        /// among those one acknowledgement tells of.
        trip: Duration,
        told: Instant,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Least {
    Unknown,
    Trip { trip: Duration, at: Instant },
}

/// Whether segments were ever seen to arrive out of their order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Order {
    Kept,
    Broken,
}

/// Whether a duplicate was told in this round trip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Round {
    Quiet,
    /// One was, and the round ends with this number.
    Told(SequenceNumber),
}

/// The loss probe (7).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Probe {
    /// One may go.
    Ready,
    /// One went, and TLP.end_seq is `end`.
    Out {
        end: SequenceNumber,
        carried: Carried,
        since: Measured,
    },
    /// It was answered, and no round trip was measured since it went: the next
    /// would keep one from being measured (7.3, condition 2).
    Spent,
}

/// Whether a round trip was measured since the last probe went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Measured {
    No,
    Yes,
}

/// What a probe carried: TLP.is_retrans.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Carried {
    /// Octets that had not gone before.
    New,
    /// The last segment again.
    Again,
}

/// How the sender is, for the reordering window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mood {
    Open,
    Recovering,
}

/// What a look for losses found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Found {
    /// When the newest of the lost ones went; none is lost without it.
    pub(crate) latest: Option<Instant>,
    /// Others are lost if they are not there by then.
    pub(crate) settles: Option<Instant>,
}

/// Whether a loss was mended by the probe itself (7.4.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mended {
    Nothing,
    ByProbe,
}

/// An acknowledgement, for the probe.
pub(crate) struct Answer<'a> {
    pub(crate) number: SequenceNumber,
    pub(crate) blocks: &'a [SackBlock],
    /// SND.UNA moved by so many.
    pub(crate) acknowledged: Span,
}

impl Rack {
    /// `trip` is the handshake's round trip: it is a measurement as any other
    /// (6.2, step 1).
    pub(crate) const fn new(now: Instant, first: SequenceNumber, trip: Option<Duration>) -> Self {
        Self {
            newest: Newest::None,
            least: match trip {
                Some(trip) => Least::Trip { trip, at: now },
                None => Least::Unknown,
            },
            forward: first,
            order: Order::Kept,
            quarters: 1,
            persists: PERSISTS,
            round: Round::Quiet,
            probe: Probe::Ready,
        }
    }

    /// `segment` is with the peer (6.2, steps 1 to 3).
    #[optimize(speed)] pub(crate) fn delivered(&mut self, now: Instant, segment: &Delivered) {
        let trip = now.saturating_duration_since(segment.sent);
        let highest = later(self.forward, segment.end);
        if segment.times == Times::Once && highest != segment.end {
            self.order = Order::Broken;
        }
        self.forward = highest;
        // Of one that went again, it is not told which copy arrived: one that
        // went less than a round trip ago was not it, and with no round trip
        // known nothing says that it was.
        if segment.times == Times::Again
            && !matches!(self.least, Least::Trip { trip: least, .. } if trip >= least)
        {
            return;
        }
        if segment.times == Times::Once {
            self.least = match self.least {
                Least::Trip { trip: least, at }
                    if least < trip && now < at.saturating_add(LEAST_FOR) =>
                {
                    self.least
                }
                _ => Least::Trip { trip, at: now },
            };
        }
        let (mut at, mut end, mut last) = (segment.sent, segment.end, trip);
        if let Newest::Went {
            at: known,
            end: known_end,
            trip: other,
            told,
        } = self.newest
        {
            if !sent_after(at, end, known, known_end) {
                (at, end) = (known, known_end);
            }
            // They come in the stream's order. The one that went last has the
            // least round trip.
            if told == now {
                last = last.min(other);
            }
        }
        self.newest = Newest::Went {
            at,
            end,
            trip: last,
            told: now,
        };
    }

    /// A round trip was measured: a probe may go again, once the last is
    /// answered.
    #[optimize(speed)] pub(crate) fn measured(&mut self) {
        match &mut self.probe {
            Probe::Ready => {}
            Probe::Out { since, .. } => *since = Measured::Yes,
            Probe::Spent => self.probe = Probe::Ready,
        }
    }

    /// A recovery ended (6.2, step 4).
    pub(crate) const fn recovered(&mut self) {
        self.persists = self.persists.saturating_sub(1);
        if self.persists == 0 {
            self.quarters = 1;
            self.persists = PERSISTS;
        }
    }

    /// What `answer` says of duplicates (6.2, step 4) and of a probe (7.4.2).
    #[optimize(speed)] pub(crate) fn answered(&mut self, answer: &Answer<'_>, high: SequenceNumber) -> Mended {
        let first_with_peer = answer.number;
        if let Round::Told(end) = self.round
            && end.to(first_with_peer) != Way::Behind
        {
            self.round = Round::Quiet;
        }
        let duplicate = duplicate(answer);
        if duplicate.is_some() && self.round == Round::Quiet {
            self.round = Round::Told(high);
            self.quarters = self.quarters.saturating_add(1);
            self.persists = PERSISTS;
        }
        let Probe::Out {
            end,
            carried,
            since,
        } = self.probe
        else {
            return Mended::Nothing;
        };
        let answered = match since {
            Measured::No => Probe::Spent,
            Measured::Yes => Probe::Ready,
        };
        if end.to(answer.number) == Way::Behind {
            return Mended::Nothing;
        }
        let twice = duplicate.is_some_and(|block| block.right == end)
            || (answer.acknowledged == Span::ZERO && answer.blocks.is_empty());
        match carried {
            Carried::New => self.probe = answered,
            Carried::Again if twice => self.probe = answered,
            Carried::Again if answer.number != end => {
                self.probe = answered;
                return Mended::ByProbe;
            }
            // Its own acknowledgement: which copy it is of, a later one says.
            Carried::Again => {}
        }
        Mended::Nothing
    }

    /// RACK.reo_wnd (6.2, step 4).
    #[optimize(speed)] fn window(&self, mood: Mood, kept: u16, rto: &Rto) -> Duration {
        if self.order == Order::Kept && (mood == Mood::Recovering || kept >= COPIES) {
            return Duration::ZERO;
        }
        let Least::Trip { trip, .. } = self.least else {
            return Duration::ZERO;
        };
        let quarter = trip.divided::<4>();
        let window = quarter
            .checked_mul(u64::from(self.quarters))
            .unwrap_or(quarter);
        rto.smoothed()
            .map_or(window, |smoothed| window.min(smoothed))
    }

    /// Take for lost what is (6.2, step 5).
    #[optimize(speed)] pub(crate) fn detect(
        &self,
        now: Instant,
        mood: Mood,
        rto: &Rto,
        flight: &mut FlightView,
    ) -> Found {
        let Newest::Went { at, end, trip, .. } = self.newest else {
            return Found::default();
        };
        let (mut latest, mut settles) = (None, None);
        let wait = both(trip, self.window(mood, flight.kept(), rto));
        flight.lose(|segment| {
            if !sent_after(at, end, segment.sent, segment.end) {
                return Fate::Stays;
            }
            let until = segment.sent.saturating_add(wait);
            if until > now {
                settles = settles.max(Some(until));
                return Fate::Stays;
            }
            latest = latest.max(Some(segment.sent));
            Fate::Lost
        });
        Found { latest, settles }
    }

    /// The retransmission timer ran out: the first segment is lost, and each
    /// that went a round trip ago (6.3).
    pub(crate) fn ran_out(&mut self, now: Instant, rto: &Rto, flight: &mut FlightView) {
        self.probe = match self.probe {
            Probe::Ready => Probe::Ready,
            Probe::Out { .. } | Probe::Spent => Probe::Spent,
        };
        flight.forget_kept();
        flight.lose_first();
        let trip = match self.newest {
            Newest::None => return,
            Newest::Went { trip, .. } => trip,
        };
        let wait = both(trip, self.window(Mood::Recovering, 0, rto));
        flight.lose(|segment| {
            if segment.sent.saturating_add(wait) <= now {
                Fate::Lost
            } else {
                Fate::Stays
            }
        });
    }

    /// How long an acknowledgement of `flight` is awaited before a probe
    /// goes, if one may (7.2 and 7.3).
    #[optimize(speed)] pub(crate) fn awaits(&self, mood: Mood, rto: &Rto, flight: &FlightView) -> Option<Duration> {
        let quiet = flight.kept() == 0 && flight.lost() == 0 && flight.segments() != 0;
        if mood != Mood::Open || !quiet || self.probe != Probe::Ready {
            return None;
        }
        Some(match rto.smoothed() {
            None => PROBE_UNMEASURED,
            Some(smoothed) => {
                let twice = both(smoothed, smoothed);
                if flight.segments() == 1 {
                    both(twice, LONE_WAITS)
                } else {
                    twice
                }
            }
        })
    }

    /// A probe went, and `high` is SND.NXT behind it.
    pub(crate) const fn probed(&mut self, high: SequenceNumber, carried: Carried) {
        self.probe = Probe::Out {
            end: high,
            carried,
            since: Measured::No,
        };
    }
}

/// One wait and another behind it.
#[optimize(speed)] fn both(one: Duration, other: Duration) -> Duration {
    one.checked_add(other).unwrap_or(one)
}

/// RACK_sent_after: the later in time, and of one time the higher in number.
#[optimize(speed)] fn sent_after(
    one: Instant,
    one_end: SequenceNumber,
    other: Instant,
    other_end: SequenceNumber,
) -> bool {
    one > other || (one == other && span(other_end, one_end) != Span::ZERO)
}

/// The octets that arrived twice, if `answer` says so: its first block then
/// lies before what it acknowledges, or within the second (RFC 2883, 4).
#[optimize(speed)] fn duplicate(answer: &Answer<'_>) -> Option<SackBlock> {
    let (first, rest) = answer.blocks.split_first()?;
    let old = first.right.to(answer.number) != Way::Behind;
    let within = rest.first().is_some_and(|second| {
        second.left.to(first.left) != Way::Behind && first.right.to(second.right) != Way::Behind
    });
    (old || within).then_some(*first)
}

#[cfg(test)]
mod tests;
