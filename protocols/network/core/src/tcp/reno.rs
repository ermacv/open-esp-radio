//! How much may be under way: slow start and congestion avoidance, and how a
//! window comes down after a loss.
//!
//! SOURCE: RFC 5681, 3.1 (Slow Start and Congestion Avoidance) and 4.1
//! (Restarting Idle Connections); RFC 6928, 2 (the first window); RFC 9937, 6 (Proportional Rate Reduction),
//! which spreads the halving over a round trip and serves a peer with
//! selective acknowledgements and one without alike.

use oer_portable_time_values::Instant;
use oer_protocols_network_wire::tcp::{SegmentSize, SequenceNumber, Span, Way};

/// How many segments slow start grows by for one acknowledgement at the most.
///
/// DEPARTURE: RFC 5681, 3.1, has one, and so a peer that acknowledges each second
/// segment, or a chain of them at once, makes the start slower than it is meant.
/// RFC 9406, 4.2, has up to eight for who does not pace, beside a way out of slow
/// start as the round trip grows, which is not here: so it is half of that. The
/// owner's word, 2027-01-02, for now.
const GROWS_BY: u8 = 4;
/// The first window of a connection, and the one behind a rest, in segments.
///
/// DEPARTURE: RFC 5681, 3.1, has two to four, [`CAREFUL`]. RFC 6928, 2, an
/// experiment that became what the Internet does, has ten. The owner's word,
/// 2027-01-02, for now.
const BEGINS_WITH: u8 = 10;
/// RFC 6928, 2, equation (1): of larger segments ten are fewer, so that they are
/// no more octets than these, or two.
const BEGINS_WITHIN: Span = match Span::new(14_600) {
    Ok(octets) => octets,
    Err(_) => panic!("a window"),
};
/// RFC 6928, 2, has who lost some of a first window, with more than these sent,
/// begin with fewer behind a rest. Here it is who lost some while the window was
/// not yet twice the first one: in the first round trips, or on a way that never
/// carries much more.
const TELLS: Span = match Span::new(4096) {
    Ok(octets) => octets,
    Err(_) => panic!("a window"),
};

/// The congestion window of one connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Reno {
    /// SMSS: the largest text we send in a segment.
    segment: SegmentSize,
    /// cwnd.
    window: Span,
    /// ssthresh: below it the window doubles in a round trip, from it on it
    /// grows by a segment. It begins as high as it can be.
    threshold: Span,
    /// Octets acknowledged toward the next growth from `threshold` on.
    counted: Span,
    begins: Begins,
    recovery: Recovery,
}

/// How a window begins behind a rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Begins {
    /// With [`BEGINS_WITH`] segments.
    Widely,
    /// The way lost some of a window not twice as large: as RFC 5681, 3.1 has it.
    Carefully,
}

/// What a loss is still being mended by. Each ends when `until`, SND.NXT at
/// its beginning, is acknowledged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Recovery {
    None,
    /// Acknowledgements told of the loss.
    Fast {
        until: SequenceNumber,
        rate: Rate,
    },
    /// The retransmission timer did.
    TimedOut {
        until: SequenceNumber,
    },
}

/// The state of a proportional reduction (RFC 9937, 6.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Rate {
    /// When it began: a segment lost that went later is another loss.
    since: Instant,
    /// RecoverFS.
    flight: Span,
    /// prr_delivered.
    delivered: Span,
    /// prr_out.
    out: Span,
}

impl Rate {
    /// prr_delivered * ssthresh / RecoverFS, rounded up: what may have gone by now.
    fn share(&self, threshold: Span) -> Span {
        let flight = u64::from(self.flight.get());
        u64::from(self.delivered.get())
            .saturating_mul(u64::from(threshold.get()))
            .saturating_add(flight.saturating_sub(1))
            .checked_div(flight)
            .and_then(|share| u32::try_from(share).ok())
            .and_then(|share| Span::new(share).ok())
            .unwrap_or(Span::MAX)
    }

    /// Octets of the flight it began with that nobody told of as delivered.
    pub(crate) fn still(&self) -> Span {
        self.flight.less(self.delivered)
    }
}

/// The flight a loss was found in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Losing {
    /// SND.NXT.
    pub(crate) until: SequenceNumber,
    /// FlightSize before the acknowledgement that told of it.
    pub(crate) outstanding: Span,
    /// RecoverFS: what may still be told of as delivered.
    pub(crate) flight: Span,
}

/// SafeACK: whether an acknowledgement moved SND.UNA and told of no loss.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Going {
    Well,
    Unsure,
}

impl Reno {
    /// The window of a connection whose SYN went `syn`, in segments of
    /// `segment`.
    pub(crate) const fn new(segment: SegmentSize, syn: SynWent) -> Self {
        let mut reno = Self {
            segment,
            window: segment.span(),
            threshold: Span::MAX,
            counted: Span::ZERO,
            begins: Begins::Widely,
            recovery: Recovery::None,
        };
        if matches!(syn, SynWent::Once) {
            reno.window = reno.initial();
        }
        reno
    }

    /// IW, and RW as far as the window had grown.
    const fn initial(&self) -> Span {
        let (ten, two) = (self.segments(BEGINS_WITH), self.two());
        match self.begins {
            Begins::Widely if ten.get() <= BEGINS_WITHIN.get() => ten,
            Begins::Widely if two.get() <= BEGINS_WITHIN.get() => BEGINS_WITHIN,
            Begins::Widely => two,
            Begins::Carefully => self.careful(),
        }
    }

    /// Two, three or four segments by their size.
    const fn careful(&self) -> Span {
        let two = self.two();
        match self.segment.get() {
            2191.. => two,
            1096.. => two.saturating_and(self.segment.span()),
            _ => two.saturating_and(two),
        }
    }

    /// So many segments.
    const fn segments(&self, segments: u8) -> Span {
        let octets = self.segment.span().get().saturating_mul(segments as u32);
        match Span::new(octets) {
            Ok(span) => span,
            Err(_) => Span::MAX,
        }
    }

    /// Two segments: the least a threshold comes down to.
    const fn two(&self) -> Span {
        self.segment.span().saturating_and(self.segment.span())
    }

    /// What may be under way.
    #[cfg(test)]
    pub(crate) fn window(&self) -> Span {
        self.window
    }

    /// How much may go with `under_way` in the network. As the window comes
    /// down a whole segment goes for any part of one (RFC 9937, 3: none may
    /// go once the data in flight "matches or exceeds cwnd"), or the first
    /// repeat would wait for a second acknowledgement.
    pub(crate) fn room(&self, under_way: Span) -> Span {
        let left = self.window.less(under_way);
        match self.recovery {
            Recovery::Fast { .. } if left != Span::ZERO => left.max(self.segment.span()),
            Recovery::Fast { .. } | Recovery::None | Recovery::TimedOut { .. } => left,
        }
    }

    pub(crate) const fn recovery(&self) -> Recovery {
        self.recovery
    }

    /// SND.UNA is `first`, `new` octets further than before: a recovery ends
    /// when all that was sent before it is acknowledged, and the window is the
    /// threshold then. Whether one ended.
    ///
    /// Else the window grows, but not while it comes down. The growth is by
    /// what was acknowledged, equation (2), and never by how many
    /// acknowledgements said it.
    pub(crate) fn acknowledged(&mut self, first: SequenceNumber, new: Span) -> Ended {
        match self.recovery {
            Recovery::Fast { until, .. } if until.to(first) != Way::Behind => {
                self.window = self.threshold;
                self.counted = Span::ZERO;
                self.recovery = Recovery::None;
                return Ended::Yes;
            }
            Recovery::TimedOut { until } if until.to(first) != Way::Behind => {
                self.recovery = Recovery::None;
                self.grows(new, 1);
                return Ended::Yes;
            }
            Recovery::Fast { .. } => {}
            Recovery::None => self.grows(new, GROWS_BY),
            // What one says then may have arrived long ago (RFC 3465, 2.3).
            Recovery::TimedOut { .. } => self.grows(new, 1),
        }
        Ended::No
    }

    /// Grow by what was acknowledged: below the threshold by so many `segments` at most.
    fn grows(&mut self, new: Span, segments: u8) {
        if self.window < self.threshold {
            let on = new.min(self.segments(segments));
            self.window = self.window.saturating_and(on);
            return;
        }
        self.counted = self.counted.saturating_and(new);
        if self.counted >= self.window {
            self.counted = self.counted.less(self.window);
            self.window = self.window.saturating_and(self.segment.span());
        }
    }

    /// A loss was found with `outstanding` octets under way, before the window comes down.
    fn tells(&mut self, outstanding: Span) {
        if self.window.half() < self.initial() && outstanding > TELLS {
            self.begins = Begins::Carefully;
        }
    }

    /// Equation (4). What went past the window, by limited transmit or as a
    /// probe, is not of the flight it halves (RFC 5681, 3.2, step 2).
    fn half(&self, outstanding: Span) -> Span {
        outstanding.min(self.window).half().max(self.two())
    }

    /// Acknowledgements told at `now` that a segment is lost which went at
    /// `sent`: once for all that went before, and once more for each loss of
    /// what went since, the repeats among them (RFC 5681, 4.3: "two
    /// indications of congestion"). With `under_way` left in the network one
    /// segment goes at once, and what follows is for [`Self::delivered`] to
    /// say.
    pub(crate) fn lost(&mut self, now: Instant, sent: Instant, losing: &Losing, under_way: Span) {
        self.threshold = match self.recovery {
            Recovery::None => {
                self.tells(losing.outstanding);
                self.half(losing.outstanding)
            }
            Recovery::Fast { rate, .. } if sent >= rate.since => {
                self.threshold.half().max(self.two())
            }
            // The timer took the window down to one segment.
            Recovery::Fast { .. } | Recovery::TimedOut { .. } => return,
        };
        self.counted = Span::ZERO;
        self.window = under_way.saturating_and(self.segment.span());
        self.recovery = Recovery::Fast {
            until: losing.until,
            rate: Rate {
                since: now,
                flight: losing.flight.max(Span::ONE),
                delivered: Span::ZERO,
                out: Span::ZERO,
            },
        };
    }

    /// An acknowledgement told of `delivered` octets, with `under_way` left in
    /// the network: how much may go for it while the window comes down (RFC
    /// 9937, 6.2).
    pub(crate) fn delivered(&mut self, delivered: Span, under_way: Span, going: Going) {
        let Recovery::Fast { rate, .. } = &mut self.recovery else {
            return;
        };
        if delivered == Span::ZERO {
            return;
        }
        rate.delivered = rate.delivered.saturating_and(delivered);
        let count = if under_way > self.threshold {
            rate.share(self.threshold).less(rate.out)
        } else {
            let conserved = rate.delivered.less(rate.out).max(delivered);
            let bound = match going {
                Going::Well => conserved.saturating_and(self.segment.span()),
                Going::Unsure => conserved,
            };
            bound.min(self.threshold.less(under_way))
        };
        // The first of a recovery goes in any case.
        let count = if rate.out == Span::ZERO && count == Span::ZERO {
            self.segment.span()
        } else {
            count
        };
        self.window = under_way.saturating_and(count);
    }

    /// `octets` went.
    pub(crate) fn went(&mut self, octets: Span) {
        if let Recovery::Fast { rate, .. } = &mut self.recovery {
            rate.out = rate.out.saturating_and(octets);
        }
    }

    /// A loss was mended before it was told of: the window is what a recovery
    /// would leave (RFC 8985, 7.4.2).
    pub(crate) fn mended(&mut self, outstanding: Span) {
        if self.recovery == Recovery::None {
            self.tells(outstanding);
            self.threshold = self.half(outstanding);
            self.window = self.threshold;
            self.counted = Span::ZERO;
        }
    }

    /// The timer ran out with `flight` octets under way and SND.NXT at
    /// `until`: equation (4), and the loss window. A second time for the same
    /// segment leaves the threshold.
    pub(crate) fn ran_out(&mut self, flight: Span, until: SequenceNumber, again: Again) {
        if again == Again::First {
            self.tells(flight);
            self.threshold = flight.half().max(self.two());
        }
        self.window = self.segment.span();
        self.counted = Span::ZERO;
        self.recovery = Recovery::TimedOut { until };
    }

    /// The way takes segments of `segment` at most, and what was larger
    /// goes again, up to `until`. That is no congestion: the window begins at
    /// one segment, and slow start brings it back to where it was (RFC 1191,
    /// 6.4).
    pub(crate) fn narrows(&mut self, segment: SegmentSize, until: SequenceNumber) {
        self.threshold = match self.recovery {
            Recovery::None => self.threshold.max(self.window),
            // It was coming down to there.
            Recovery::Fast { .. } | Recovery::TimedOut { .. } => self.threshold,
        };
        self.segment = segment;
        self.window = self.segment.span();
        self.counted = Span::ZERO;
        self.recovery = Recovery::TimedOut { until };
    }

    /// Nothing was sent for a retransmission timeout: the window is the
    /// first one at most (4.1).
    pub(crate) fn rested(&mut self) {
        self.window = self.window.min(self.initial());
    }

    #[cfg(test)]
    const fn threshold(&self) -> Span {
        self.threshold
    }
}

/// Whether a recovery ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ended {
    Yes,
    No,
}

/// How the SYN went: a repeated one leaves a first window of one segment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SynWent {
    Once,
    Repeated,
}

/// Whether the timer ran out for this segment before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Again {
    First,
    Again,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SND.UNA, past the end of every recovery.
    const FAR: SequenceNumber = SequenceNumber::new(0);

    fn size(octets: u16) -> SegmentSize {
        SegmentSize::new(octets).unwrap()
    }

    fn span(octets: u32) -> Span {
        Span::new(octets).unwrap()
    }

    /// RFC 6928, 2, equation (1).
    #[test]
    fn the_first_window_is_by_the_segments_size() {
        for (segment, window) in [
            (536, 5360),
            (1460, 14_600),
            (1461, 14_600),
            (7300, 14_600),
            (7301, 14_602),
        ] {
            assert_eq!(
                Reno::new(size(segment), SynWent::Once).window(),
                span(window)
            );
            assert_eq!(
                Reno::new(size(segment), SynWent::Repeated).window(),
                span(u32::from(segment))
            );
        }
    }

    #[test]
    fn slow_start_grows_by_what_is_acknowledged_four_segments_at_most() {
        let mut reno = Reno::new(size(1000), SynWent::Repeated);
        for (acknowledged, window) in [(1, 1001), (2000, 3001), (4000, 7001), (9000, 11_001)] {
            reno.acknowledged(FAR, span(acknowledged));
            assert_eq!(reno.window(), span(window), "{acknowledged}");
        }
    }

    /// RFC 3465, 2.3: until all that went before the timer ran out is
    /// acknowledged, one segment for each, however many it is of.
    #[test]
    fn behind_the_timer_it_grows_by_one_until_the_flight_is_acknowledged() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        for _ in 0..10 {
            reno.acknowledged(FAR, span(4000));
        }
        reno.ran_out(span(50_000), SequenceNumber::new(50_000), Again::First);
        for (at, window) in [
            (20_000, 2000),
            (40_000, 3000),
            (50_000, 4000),
            (54_000, 8000),
        ] {
            reno.acknowledged(SequenceNumber::new(at), span(4000));
            assert_eq!(reno.window(), span(window), "{at}");
        }
    }

    /// RFC 6928, 2: a loss of more than 4 KB, before the window was twice the first
    /// one, has the next ones begin as RFC 5681, 3.1. A later one says nothing of it.
    #[test]
    fn a_beginning_that_lost_is_followed_by_careful_ones() {
        for (segment, acknowledgements, flight, begins) in [
            (1000, 0, 5000, 4000),
            (1460, 0, 5000, 3 * 1460),
            (2191, 0, 5000, 2 * 2191),
            (1000, 2, 5000, 4000),
            (1000, 3, 5000, 10_000),
            (1000, 0, 4096, 10_000),
        ] {
            let mut reno = Reno::new(size(segment), SynWent::Once);
            for _ in 0..acknowledgements {
                reno.acknowledged(FAR, span(4000));
            }
            reno.ran_out(span(flight), FAR, Again::First);
            for _ in 0..40 {
                reno.acknowledged(FAR, span(20_000));
            }
            reno.rested();
            assert_eq!(
                reno.window(),
                span(begins),
                "{segment} {acknowledgements} {flight}"
            );
        }
    }

    /// From the threshold on: a segment for each window acknowledged, in one
    /// acknowledgement or in many.
    #[test]
    fn avoidance_grows_by_a_segment_a_window() {
        for part in [100, 500, 4000] {
            let mut reno = Reno::new(size(1000), SynWent::Once);
            reno.ran_out(span(8000), FAR, Again::First);
            assert_eq!((reno.window(), reno.threshold()), (span(1000), span(4000)));
            for _ in 0..3 {
                reno.acknowledged(FAR, span(1000));
            }
            assert_eq!(reno.window(), span(4000));
            for _ in 0..4000 / part {
                assert_eq!(reno.window(), span(4000));
                reno.acknowledged(FAR, span(part));
            }
            assert_eq!(reno.window(), span(5000));
        }
    }

    #[test]
    fn a_second_loss_of_the_same_segment_keeps_the_threshold() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.ran_out(span(20_000), FAR, Again::First);
        reno.ran_out(span(1000), FAR, Again::Again);
        assert_eq!(
            (reno.window(), reno.threshold()),
            (span(1000), span(10_000))
        );
        reno.ran_out(span(1000), FAR, Again::First);
        assert_eq!(reno.threshold(), span(2000));
    }

    #[test]
    fn a_rest_leaves_the_first_window_at_most() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        for _ in 0..10 {
            reno.acknowledged(FAR, span(1000));
        }
        assert_eq!(reno.window(), span(20_000));
        reno.rested();
        assert_eq!(reno.window(), span(10_000));
        reno.ran_out(span(4000), FAR, Again::First);
        reno.rested();
        assert_eq!(reno.window(), span(1000));
    }

    #[test]
    fn a_window_never_passes_half_of_the_circle() {
        let mut reno = Reno::new(size(u16::MAX), SynWent::Once);
        for _ in 0..80_000 {
            reno.acknowledged(FAR, Span::MAX);
        }
        assert_eq!(reno.window(), Span::MAX);
    }

    /// RFC 9937, 8: per acknowledgement what the window is, what is in the
    /// network, and how many segments go. A flight of twenty, then one more by
    /// limited transmit for each of the first two copies.
    fn figure(acks: &[(u32, u32, u32)], lost: u32) {
        const SEGMENT: u32 = 1000;
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(20 * SEGMENT);
        let now = Instant::from_micros(1000);
        let mut in_flight = 20;
        for (nth, &(window, under_way, sent)) in (1..).zip(acks) {
            in_flight -= 1;
            if nth == 3 {
                in_flight -= lost;
                let losing = Losing {
                    until: SequenceNumber::new(22 * SEGMENT),
                    outstanding: span(22 * SEGMENT),
                    // SND.NXT - SND.UNA, less three kept, and this one.
                    flight: span(20 * SEGMENT),
                };
                let left = span(in_flight * SEGMENT);
                reno.lost(now, Instant::from_micros(0), &losing, left);
            }
            assert_eq!(in_flight, under_way, "acknowledgement {nth}");
            reno.delivered(span(SEGMENT), span(in_flight * SEGMENT), Going::Unsure);
            // The figure counts in segments, a part of one as one.
            let said = reno.window().get().div_ceil(SEGMENT);
            assert_eq!(said, window, "acknowledgement {nth}");
            let may = reno.room(span(in_flight * SEGMENT)).get() / SEGMENT;
            assert_eq!(may, sent, "acknowledgement {nth}");
            reno.went(span(may * SEGMENT));
            in_flight += may;
        }
    }

    /// The figure has the segment of the twentieth acknowledgement a step
    /// before, with as much in the network as the threshold: there the text of
    /// 6.2 allows none, and it is what we follow.
    #[test]
    fn one_loss_brings_the_window_down_over_a_round_trip() {
        figure(
            &[
                (20, 19, 1),
                (20, 19, 1),
                (19, 18, 1),
                (18, 18, 0),
                (18, 17, 1),
                (17, 17, 0),
                (17, 16, 1),
                (16, 16, 0),
                (16, 15, 1),
                (15, 15, 0),
                (15, 14, 1),
                (14, 14, 0),
                (14, 13, 1),
                (13, 13, 0),
                (13, 12, 1),
                (12, 12, 0),
                (12, 11, 1),
                (11, 11, 0),
                (10, 10, 0),
                (10, 9, 1),
                (10, 9, 1),
            ],
            1,
        );
    }

    #[test]
    fn many_losses_leave_what_arrives_to_say_what_goes() {
        figure(
            &[(20, 19, 1), (20, 19, 1), (5, 4, 1), (5, 4, 1), (5, 4, 1)],
            15,
        );
    }

    /// RFC 9937, 6.2: with SND.UNA moving and nothing more lost the window
    /// climbs by a segment an acknowledgement, to the threshold and no
    /// further, and 6.4: the threshold is what it ends at.
    #[test]
    fn a_recovery_that_goes_well_climbs_to_the_threshold() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(20_000);
        let until = SequenceNumber::new(20_000);
        let losing = Losing {
            until,
            outstanding: span(20_000),
            flight: span(20_000),
        };
        let now = Instant::from_micros(5);
        reno.lost(now, Instant::from_micros(0), &losing, span(2000));
        assert_eq!(
            (reno.window(), reno.threshold()),
            (span(3000), span(10_000))
        );
        let mut under_way = 2000;
        for window in [4000, 5000, 6000, 7000, 8000, 9000, 10_000, 10_000] {
            under_way -= 1000;
            reno.delivered(span(1000), span(under_way), Going::Well);
            let may = reno.room(span(under_way)).get();
            reno.went(span(may));
            under_way += may;
            assert!(
                reno.window().get() <= window,
                "{window}: {:?}",
                reno.window()
            );
        }
        assert_eq!(under_way, 10_000);
        assert_eq!(
            reno.acknowledged(SequenceNumber::new(19_999), span(1)),
            Ended::No
        );
        assert_eq!(reno.acknowledged(until, span(1)), Ended::Yes);
        assert_eq!(reno.window(), span(10_000));
    }

    /// RFC 9937, 6.2: `CEIL(prr_delivered * ssthresh / RecoverFS)`, half an octet as one.
    #[test]
    fn the_share_of_a_recovery_is_rounded_up() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(20_000);
        let losing = Losing {
            until: SequenceNumber::new(20_000),
            outstanding: span(20_000),
            flight: span(20_000),
        };
        let at = Instant::from_micros;
        reno.lost(at(5), at(0), &losing, span(19_000));
        reno.delivered(span(1), span(19_000), Going::Unsure);
        assert_eq!(reno.window(), span(19_001));
    }

    /// RFC 9937, 6.4: however little went, the window is the threshold then.
    #[test]
    fn a_recovery_that_ends_at_once_ends_at_the_threshold() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(20_000);
        let until = SequenceNumber::new(20_000);
        let losing = Losing {
            until,
            outstanding: span(20_000),
            flight: span(20_000),
        };
        let now = Instant::from_micros(5);
        reno.lost(now, Instant::from_micros(0), &losing, span(2000));
        assert_eq!(reno.acknowledged(until, span(20_000)), Ended::Yes);
        assert_eq!(reno.window(), span(10_000));
    }

    /// RFC 1191, 6.4: a segment that was too large is no congestion. The window
    /// comes back to where it was, or to where a loss was taking it.
    #[test]
    fn a_narrower_way_leaves_the_threshold() {
        let until = SequenceNumber::new(9);
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(20_000);
        reno.threshold = span(5000);
        reno.narrows(size(500), until);
        assert_eq!((reno.window(), reno.threshold()), (span(500), span(20_000)));
        let losing = Losing {
            until,
            outstanding: span(20_000),
            flight: span(20_000),
        };
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(20_000);
        let now = Instant::from_micros(5);
        reno.lost(now, now, &losing, span(18_000));
        reno.narrows(size(500), until);
        assert_eq!((reno.window(), reno.threshold()), (span(500), span(10_000)));
    }

    /// RFC 5681, 4.3: what went before a loss was told of is of that loss, and
    /// what is lost of what went since is another.
    #[test]
    fn a_repeat_that_is_lost_halves_the_window_again() {
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(32_000);
        let losing = Losing {
            until: SequenceNumber::new(32_000),
            outstanding: span(32_000),
            flight: span(32_000),
        };
        let at = Instant::from_micros;
        reno.lost(at(100), at(10), &losing, span(20_000));
        assert_eq!(reno.threshold(), span(16_000));
        reno.lost(at(150), at(20), &losing, span(20_000));
        assert_eq!(reno.threshold(), span(16_000));
        reno.lost(at(200), at(100), &losing, span(20_000));
        assert_eq!(reno.threshold(), span(8000));
        for again in 3..9 {
            reno.lost(at(again * 100), at(again * 100 - 1), &losing, span(0));
        }
        assert_eq!(reno.threshold(), span(2000), "two segments at least");
        // The timer has taken it down already.
        reno.ran_out(span(5000), SequenceNumber::new(32_000), Again::First);
        reno.lost(at(2000), at(1999), &losing, span(0));
        assert_eq!((reno.window(), reno.threshold()), (span(1000), span(2500)));
    }

    /// What limited transmit added is not of the flight that is halved, and a
    /// loss a probe mended is halved alike (RFC 8985, 7.4.2).
    #[test]
    fn the_flight_is_halved_without_what_went_past_the_window() {
        let losing = Losing {
            until: SequenceNumber::new(12_000),
            outstanding: span(12_000),
            flight: span(12_000),
        };
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(10_000);
        reno.lost(
            Instant::from_micros(9),
            Instant::from_micros(1),
            &losing,
            span(8000),
        );
        assert_eq!(reno.threshold(), span(5000));
        let mut reno = Reno::new(size(1000), SynWent::Once);
        reno.window = span(10_000);
        reno.mended(span(6000));
        assert_eq!((reno.window(), reno.threshold()), (span(3000), span(3000)));
    }
}
