//! Lease duration estimates from earlier leases.
//!
//! Estimates only predict when a waiting request starts; no lease is
//! limited by one. Leases are charged the time they hold instead
//! ([`crate::balance`]).

use std::time::Duration;

use serde::{Deserialize, Serialize};

use oer_lab_records::history::{LeaseOutcome, LeaseRecord};

/// Estimate of work without completed history.
pub const DEFAULT_ESTIMATE: Duration = Duration::from_secs(15 * 60);
/// Completed leases of the same work considered by the estimate.
const HISTORY_SAMPLES: usize = 5;
/// The shortest estimate, and the step every estimate is a multiple of.
const MIN_ESTIMATE: Duration = Duration::from_secs(60);
const ESTIMATE_GRANULARITY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum EstimateSource {
    /// The longest of the most recent completed leases of the same work, or
    /// the sum of that for each scenario.
    History {
        samples: usize,
    },
    Default,
}

impl std::fmt::Display for EstimateSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::History { samples } => write!(f, "from {samples} earlier lease(s)"),
            Self::Default => f.write_str("default; no history for this work"),
        }
    }
}

/// Estimate how long `work` holds the stand: earlier leases of the same
/// work, then the sum over `scenarios` of earlier single-scenario leases of
/// each, then the default.
pub fn estimate(
    work: &str,
    scenarios: &[String],
    history: &[LeaseRecord],
) -> (Duration, EstimateSource) {
    let longest = |matches: &dyn Fn(&LeaseRecord) -> bool| {
        let durations = history
            .iter()
            .rev()
            .filter(|record| record.outcome == LeaseOutcome::Released && matches(record))
            .map(LeaseRecord::held)
            .take(HISTORY_SAMPLES)
            .collect::<Vec<_>>();
        durations
            .iter()
            .max()
            .map(|longest| (*longest, durations.len()))
    };
    let estimate = longest(&|record| record.work == work).or_else(|| {
        if scenarios.is_empty() {
            return None;
        }
        scenarios
            .iter()
            .try_fold((Duration::ZERO, 0), |(total, samples), scenario| {
                let (duration, count) = longest(&|record| {
                    record.scenarios.as_slice() == std::slice::from_ref(scenario)
                })?;
                Some((total.saturating_add(duration), samples + count))
            })
    });
    match estimate {
        Some((longest, samples)) => (
            stepped(longest).max(MIN_ESTIMATE),
            EstimateSource::History { samples },
        ),
        None => (DEFAULT_ESTIMATE, EstimateSource::Default),
    }
}

/// `span` up to the next multiple of [`ESTIMATE_GRANULARITY`].
fn stepped(span: Duration) -> Duration {
    let steps = span.as_millis().div_ceil(ESTIMATE_GRANULARITY.as_millis());
    ESTIMATE_GRANULARITY.saturating_mul(u32::try_from(steps).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_lab_records::standing::Standing;
    use std::time::UNIX_EPOCH;

    fn record(work: &str, seconds: u64, outcome: LeaseOutcome) -> LeaseRecord {
        LeaseRecord {
            id: 0,
            owner: "wifi".into(),
            work: work.into(),
            granted: UNIX_EPOCH,
            released: UNIX_EPOCH + Duration::from_secs(seconds),
            outcome,
            charged: Duration::from_secs(seconds),
            balance_after: Standing::ZERO,
            reason: None,
            preempted: None,
            scenarios: Vec::new(),
            run: None,
            unknown: Default::default(),
        }
    }

    #[test]
    fn estimates_use_the_longest_recent_completed_lease_of_the_same_work() {
        let history = [
            record("run a", 400, LeaseOutcome::Released),
            record("run a", 100, LeaseOutcome::Released),
            record("run a", 5000, LeaseOutcome::HardLimit),
            record("run b", 3000, LeaseOutcome::Released),
            record("run a", 131, LeaseOutcome::Released),
        ];
        assert_eq!(
            estimate("run a", &[], &history),
            (
                Duration::from_secs(420),
                EstimateSource::History { samples: 3 }
            )
        );
        assert_eq!(
            estimate("run c", &[], &history),
            (DEFAULT_ESTIMATE, EstimateSource::Default)
        );
        let short = [record("smoke", 3, LeaseOutcome::Released)];
        assert_eq!(estimate("smoke", &[], &short).0, Duration::from_secs(60));
    }

    #[test]
    fn a_new_series_is_estimated_from_its_scenarios_single_leases() {
        let single = |scenario: &str, seconds| LeaseRecord {
            scenarios: vec![scenario.to_owned()],
            work: format!("run {scenario} --stand-file /x"),
            ..record("", seconds, LeaseOutcome::Released)
        };
        let history = [single("a", 100), single("a", 200), single("b", 50)];
        let series = [String::from("a"), String::from("b")];
        assert_eq!(
            estimate("run a b", &series, &history),
            (
                Duration::from_secs(270),
                EstimateSource::History { samples: 3 }
            )
        );
        let unknown = [String::from("a"), String::from("c")];
        assert_eq!(
            estimate("run a c", &unknown, &history).1,
            EstimateSource::Default
        );
    }
}
