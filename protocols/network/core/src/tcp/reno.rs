//! How much may be under way: slow start and congestion avoidance.
//!
//! SOURCE: RFC 5681, 3.1 (Slow Start and Congestion Avoidance) and 4.1
//! (Restarting Idle Connections).

use oer_protocols_network_wire::tcp::Span;

/// The congestion window of one connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Reno {
    /// SMSS: the largest text we send in a segment.
    segment: u32,
    /// cwnd.
    window: u32,
    /// ssthresh: below it the window doubles in a round trip, from it on it
    /// grows by a segment. It begins as high as it can be.
    threshold: u32,
    /// Octets acknowledged toward the next growth from `threshold` on.
    counted: u32,
}

impl Reno {
    /// The window of a connection whose SYN went `syn`, in segments of
    /// `segment` octets.
    pub(crate) const fn new(segment: u16, syn: SynWent) -> Self {
        let segment = if segment == 0 { 1 } else { segment as u32 };
        let mut reno = Self {
            segment,
            window: segment,
            threshold: u32::MAX,
            counted: 0,
        };
        if matches!(syn, SynWent::Once) {
            reno.window = reno.initial();
        }
        reno
    }

    /// IW: two, three or four segments by their size.
    const fn initial(&self) -> u32 {
        let segments = match self.segment {
            2191.. => 2,
            1096.. => 3,
            _ => 4,
        };
        self.segment.saturating_mul(segments)
    }

    /// What may be under way.
    pub(crate) fn window(&self) -> Span {
        Span::new(self.window).unwrap_or(Span::MAX)
    }

    /// `new` octets were acknowledged for the first time. The growth is by
    /// what was acknowledged, equation (2), and never by how many
    /// acknowledgements said it.
    pub(crate) fn acknowledged(&mut self, new: Span) {
        if self.window < self.threshold {
            let on = new.get().min(self.segment);
            self.window = self.window.saturating_add(on);
            return;
        }
        self.counted = self.counted.saturating_add(new.get());
        if self.counted >= self.window {
            self.counted = self.counted.saturating_sub(self.window);
            self.window = self.window.saturating_add(self.segment);
        }
    }

    /// The timer ran out with `flight` octets under way: equation (4), and
    /// the loss window. A second time for the same segment leaves the
    /// threshold.
    pub(crate) fn ran_out(&mut self, flight: Span, again: Again) {
        if again == Again::First {
            let half = flight.get() >> 1;
            self.threshold = half.max(self.segment.saturating_mul(2));
        }
        self.window = self.segment;
        self.counted = 0;
    }

    /// Nothing was sent for a retransmission timeout: the window is the
    /// first one at most (4.1).
    pub(crate) fn rested(&mut self) {
        self.window = self.window.min(self.initial());
    }

    #[cfg(test)]
    const fn threshold(&self) -> u32 {
        self.threshold
    }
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

    fn span(octets: u32) -> Span {
        Span::new(octets).unwrap()
    }

    #[test]
    fn the_first_window_is_by_the_segments_size() {
        for (segment, window) in [
            (536, 4 * 536),
            (1095, 4 * 1095),
            (1096, 3 * 1096),
            (1460, 3 * 1460),
            (2190, 3 * 2190),
            (2191, 2 * 2191),
        ] {
            assert_eq!(Reno::new(segment, SynWent::Once).window(), span(window));
            assert_eq!(
                Reno::new(segment, SynWent::Repeated).window(),
                span(u32::from(segment))
            );
        }
    }

    #[test]
    fn slow_start_grows_by_what_is_acknowledged_a_segment_at_most() {
        let mut reno = Reno::new(1000, SynWent::Repeated);
        reno.acknowledged(span(1));
        assert_eq!(reno.window(), span(1001));
        reno.acknowledged(span(5000));
        assert_eq!(reno.window(), span(2001));
    }

    /// From the threshold on: a segment for each window acknowledged, in one
    /// acknowledgement or in many.
    #[test]
    fn avoidance_grows_by_a_segment_a_window() {
        for part in [100, 500, 4000] {
            let mut reno = Reno::new(1000, SynWent::Once);
            reno.ran_out(span(8000), Again::First);
            assert_eq!((reno.window(), reno.threshold()), (span(1000), 4000));
            for _ in 0..3 {
                reno.acknowledged(span(1000));
            }
            assert_eq!(reno.window(), span(4000));
            for _ in 0..4000 / part {
                assert_eq!(reno.window(), span(4000));
                reno.acknowledged(span(part));
            }
            assert_eq!(reno.window(), span(5000));
        }
    }

    #[test]
    fn a_second_loss_of_the_same_segment_keeps_the_threshold() {
        let mut reno = Reno::new(1000, SynWent::Once);
        reno.ran_out(span(20_000), Again::First);
        reno.ran_out(span(1000), Again::Again);
        assert_eq!((reno.window(), reno.threshold()), (span(1000), 10_000));
        reno.ran_out(span(1000), Again::First);
        assert_eq!(reno.threshold(), 2000);
    }

    #[test]
    fn a_rest_leaves_the_first_window_at_most() {
        let mut reno = Reno::new(1000, SynWent::Once);
        for _ in 0..10 {
            reno.acknowledged(span(1000));
        }
        assert_eq!(reno.window(), span(14_000));
        reno.rested();
        assert_eq!(reno.window(), span(4000));
        reno.ran_out(span(4000), Again::First);
        reno.rested();
        assert_eq!(reno.window(), span(1000));
    }

    #[test]
    fn a_window_never_passes_half_of_the_circle() {
        let mut reno = Reno::new(u16::MAX, SynWent::Once);
        for _ in 0..80_000 {
            reno.acknowledged(Span::MAX);
        }
        assert_eq!(reno.window(), Span::MAX);
    }
}
