//! A completed lease, as the history (`history.jsonl` in the stand's state
//! directory, written by `oer_lab_arbiter::history`) keeps it: the
//! input of duration estimates and the status report.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::{moments, spans, standing::Standing};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LeaseOutcome {
    Released,
    /// The holder exited without releasing; another process reaped it.
    Abandoned,
    /// Released at a boundary to a waiter with a higher balance, to queue
    /// its remaining work.
    YieldedToBalance,
    /// Terminated at the hard limit every lease has.
    HardLimit,
    /// Stopped by `cargo stand preempt`; the record names who and why.
    PreemptedOnRequest,
}

impl LeaseOutcome {
    /// The outcome's name in the status report's text.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Released => "Released",
            Self::Abandoned => "Abandoned",
            Self::YieldedToBalance => "YieldedToBalance",
            Self::HardLimit => "HardLimit",
            Self::PreemptedOnRequest => "PreemptedOnRequest",
        }
    }
}

/// Why a lease was granted: its owner's balance against the other owners
/// whose conflicting requests waited.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct GrantReason {
    #[serde(rename = "balance_ms")]
    pub balance: Standing,
    pub over: Vec<OwnerBalance>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OwnerBalance {
    pub owner: String,
    #[serde(rename = "balance_ms")]
    pub balance: Standing,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LeaseRecord {
    pub id: u64,
    pub owner: String,
    pub work: String,
    #[serde(rename = "granted_unix", with = "moments::seconds")]
    pub granted: SystemTime,
    #[serde(rename = "released_unix", with = "moments::seconds")]
    pub released: SystemTime,
    pub outcome: LeaseOutcome,
    /// The held time charged to the owner.
    #[serde(default, rename = "charged_ms", with = "spans::millis")]
    pub charged: Duration,
    /// The owner's balance at release.
    #[serde(default, rename = "balance_after_ms")]
    pub balance_after: Standing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<GrantReason>,
    /// Who stopped the lease with `cargo stand preempt`, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preempted: Option<crate::preempt::Preemption>,
    /// HIL scenarios the lease executed, when its holder named them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenarios: Vec<String>,
    /// The HIL run the lease executed, when a runner requested it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub unknown: crate::unknown::Unknown,
}

impl LeaseRecord {
    /// How long the lease was held: the time charged. One preempted is
    /// charged no longer, so its stamps tell it, on the wall clock.
    pub fn held(&self) -> Duration {
        match self.preempted {
            None => self.charged,
            Some(_) => self
                .released
                .duration_since(self.granted)
                .unwrap_or(Duration::ZERO),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outcome_s_text_is_its_variant() {
        for outcome in [
            LeaseOutcome::Released,
            LeaseOutcome::Abandoned,
            LeaseOutcome::YieldedToBalance,
            LeaseOutcome::HardLimit,
            LeaseOutcome::PreemptedOnRequest,
        ] {
            assert_eq!(outcome.name(), format!("{outcome:?}"));
        }
    }
}
