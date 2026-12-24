//! An owner's standing on the stand: the time its requests waited for others
//! less the time its leases were held. A record tells it in milliseconds.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::status::format_duration;

/// Time waited less time used, in milliseconds: positive for an owner that
/// waited more.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Standing(i64);

/// `span`'s whole milliseconds; the largest where it holds more.
fn millis(span: Duration) -> i64 {
    i64::try_from(span.as_millis()).unwrap_or(i64::MAX)
}

impl Standing {
    /// Neither waited nor used.
    pub const ZERO: Self = Self(0);

    /// Its owner waited `time` for others.
    pub fn credit(&mut self, time: Duration) {
        self.0 = self.0.saturating_add(millis(time));
    }

    /// Its owner held the stand for `time`.
    pub fn charge(&mut self, time: Duration) {
        self.0 = self.0.saturating_sub(millis(time));
    }

    /// `elapsed` passed: it halves over each `half_life`.
    pub fn decay(&mut self, elapsed: Duration, half_life: Duration) {
        let left = 0.5_f64.powf(elapsed.div_duration_f64(half_life));
        let magnitude = Duration::from_millis(self.0.unsigned_abs())
            .mul_f64(left)
            .saturating_add(Duration::from_micros(500));
        self.0 = if self.0 < 0 {
            millis(magnitude).saturating_neg()
        } else {
            millis(magnitude)
        };
    }

    /// Keep it within `cap` either way.
    pub fn clamp_to(&mut self, cap: Duration) {
        let cap = millis(cap);
        self.0 = self.0.clamp(cap.saturating_neg(), cap);
    }

    /// The one standing of two owners that are one.
    pub fn joined(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    /// Subtract from each of `all` their mean, so that their sum stays near
    /// zero.
    pub fn centre<'a>(all: impl Iterator<Item = &'a mut Self>) {
        let all = all.collect::<Vec<_>>();
        let sum = all
            .iter()
            .fold(0_i64, |sum, standing| sum.saturating_add(standing.0));
        // None of nobody.
        let Some(mean) = i64::try_from(all.len())
            .ok()
            .and_then(|count| sum.checked_div(count))
        else {
            return;
        };
        for standing in all {
            standing.0 = standing.0.saturating_sub(mean);
        }
    }
}

/// `+12m`, `-3m30s`, `0s`.
impl std::fmt::Display for Standing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let magnitude = format_duration(Duration::from_millis(self.0.unsigned_abs()));
        let sign = match self.0.signum() {
            1 => "+",
            -1 => "-",
            _ => "",
        };
        f.pad(&format!("{sign}{magnitude}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    fn waited(time: Duration) -> Standing {
        let mut standing = Standing::ZERO;
        standing.credit(time);
        standing
    }

    #[test]
    fn a_standing_halves_over_its_half_life_either_way() {
        let mut owed = waited(HOUR);
        owed.decay(2 * HOUR, 2 * HOUR);
        assert_eq!(owed, waited(HOUR / 2));
        let mut used = Standing::ZERO;
        used.charge(HOUR);
        used.decay(4 * HOUR, 2 * HOUR);
        assert_eq!(format!("{used:>8}"), "    -15m");
        used.decay(Duration::ZERO, HOUR);
        assert_eq!(used.to_string(), "-15m");
    }

    #[test]
    fn standings_are_centred_joined_and_capped() {
        let mut all = [waited(HOUR), Standing::ZERO];
        Standing::centre(all.iter_mut());
        assert_eq!(all.map(|one| one.to_string()), ["+30m", "-30m"]);
        assert_eq!(all[0].joined(all[1]), Standing::ZERO);
        Standing::centre(std::iter::empty());
        let mut long = waited(5 * HOUR);
        long.clamp_to(HOUR);
        assert_eq!(long, waited(HOUR));
        let mut endless = waited(Duration::MAX);
        endless.credit(Duration::MAX);
        assert_eq!(
            serde_json::to_string(&endless).unwrap(),
            i64::MAX.to_string()
        );
    }
}
