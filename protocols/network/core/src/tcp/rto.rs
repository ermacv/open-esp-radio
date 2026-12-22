//! The retransmission timeout.
//!
//! SOURCE: RFC 6298, 2 (The Basic Algorithm), 3 (Taking RTT Samples) and 5
//! (Managing the RTO Timer).

use oer_portable_values_time::Duration;

/// (2.1): before a round trip was measured.
const FIRST: Duration = Duration::from_secs(1);
/// (2.4): the least there is.
const LEAST: Duration = Duration::from_secs(1);
/// (2.5): the greatest, "at least 60 seconds".
const MOST: Duration = Duration::from_secs(60);
/// (5.7): when the handshake ended after a SYN was repeated.
const AFTER_LOST_SYN: Duration = Duration::from_secs(3);

/// How long an answer is awaited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Rto {
    measured: Measured,
    /// How often it ran out since the last measure: each doubles it (5.5),
    /// and a measure alone ends that (RFC 9293, 3.8.2).
    doublings: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Measured {
    Nothing,
    LostSyn,
    RoundTrip {
        smoothed: Duration,
        varies: Duration,
    },
}

impl Rto {
    pub(crate) const fn new() -> Self {
        Self {
            measured: Measured::Nothing,
            doublings: 0,
        }
    }

    /// The timeout now. The clock's granularity is a microsecond, far below
    /// [`LEAST`], so (2.3)'s G has no part in it.
    pub(crate) fn now(self) -> Duration {
        let once = match self.measured {
            Measured::Nothing => FIRST,
            Measured::LostSyn => AFTER_LOST_SYN,
            Measured::RoundTrip { smoothed, varies } => varies
                .checked_mul(4)
                .and_then(|four| smoothed.checked_add(four))
                .unwrap_or(MOST)
                .max(LEAST),
        };
        1_u64
            .checked_shl(u32::from(self.doublings))
            .and_then(|times| once.checked_mul(times))
            .unwrap_or(MOST)
            .min(MOST)
    }

    /// SRTT, once a round trip was measured.
    pub(crate) const fn smoothed(&self) -> Option<Duration> {
        match self.measured {
            Measured::Nothing | Measured::LostSyn => None,
            Measured::RoundTrip { smoothed, .. } => Some(smoothed),
        }
    }

    /// It ran out (5.5).
    pub(crate) const fn ran_out(&mut self) {
        self.doublings = self.doublings.saturating_add(1);
    }

    /// The peer answered, though it took nothing: what ran out were probes of
    /// its closed window.
    pub(crate) const fn answered(&mut self) {
        self.doublings = 0;
    }

    /// The handshake ended, and its SYN had been repeated (5.7): no round
    /// trip was measured, as no answer says which SYN it is to (3).
    pub(crate) const fn after_lost_syn(&mut self) {
        *self = Self {
            measured: Measured::LostSyn,
            doublings: 0,
        };
    }

    /// A segment sent once was acknowledged after `trip` (2.2, 2.3).
    pub(crate) fn measured(&mut self, trip: Duration) {
        let trip = trip.min(MOST);
        let measured = match self.measured {
            Measured::Nothing | Measured::LostSyn => Measured::RoundTrip {
                smoothed: trip,
                varies: part(trip, 2),
            },
            Measured::RoundTrip { smoothed, varies } => {
                let off = smoothed.max(trip).saturating_sub(smoothed.min(trip));
                Measured::RoundTrip {
                    // RTTVAR = 3/4 RTTVAR + 1/4 |SRTT - R'|, then
                    // SRTT = 7/8 SRTT + 1/8 R'.
                    varies: mean(varies, 3, off, 4),
                    smoothed: mean(smoothed, 7, trip, 8),
                }
            }
        };
        *self = Self {
            measured,
            doublings: 0,
        };
    }
}

/// `one` in `of` parts.
const fn part(one: Duration, of: u64) -> Duration {
    match one.as_micros().checked_div(of) {
        Some(micros) => Duration::from_micros(micros),
        None => one,
    }
}

/// `weight` parts of `old` and one of `new`, of `of` parts: both at most
/// [`MOST`], so nothing saturates.
const fn mean(old: Duration, weight: u64, new: Duration, of: u64) -> Duration {
    let sum = old
        .as_micros()
        .saturating_mul(weight)
        .saturating_add(new.as_micros());
    part(Duration::from_micros(sum), of)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn millis(millis: u32) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn a_timeout_is_a_second_until_measured_and_never_less() {
        let mut rto = Rto::new();
        assert_eq!(rto.now(), millis(1000));
        rto.measured(millis(3));
        assert_eq!(rto.now(), millis(1000));
        // (2.2): SRTT + 4 * RTT / 2.
        let mut rto = Rto::new();
        rto.measured(millis(800));
        assert_eq!(rto.now(), millis(2400));
    }

    /// (2.3) by its own arithmetic: SRTT 800, RTTVAR 400, then 400 ms.
    #[test]
    fn a_later_measure_weighs_an_eighth_and_a_quarter() {
        let mut rto = Rto::new();
        rto.measured(millis(800));
        rto.measured(millis(400));
        assert_eq!(rto.now(), millis(750 + 4 * 400));
        rto.measured(millis(750));
        assert_eq!(rto.now(), millis(750 + 4 * 300));
    }

    #[test]
    fn each_run_out_doubles_it_up_to_a_minute_until_a_measure() {
        let mut rto = Rto::new();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(rto.now(), Duration::from_secs(seconds));
            rto.ran_out();
        }
        for _ in 0..300 {
            rto.ran_out();
        }
        assert_eq!(rto.now(), Duration::from_secs(60));
        rto.measured(millis(10));
        assert_eq!(rto.now(), millis(1000));
    }

    #[test]
    fn after_a_lost_syn_it_is_three_seconds() {
        let mut rto = Rto::new();
        rto.ran_out();
        rto.after_lost_syn();
        assert_eq!(rto.now(), millis(3000));
        rto.measured(millis(10));
        assert_eq!(rto.now(), millis(1000));
    }

    #[test]
    fn no_measure_passes_the_longest_timeout() {
        let mut rto = Rto::new();
        rto.measured(Duration::from_micros(u64::MAX));
        assert_eq!(rto.now(), Duration::from_secs(60));
        rto.measured(Duration::from_micros(u64::MAX));
        assert_eq!(rto.now(), Duration::from_secs(60));
    }
}
