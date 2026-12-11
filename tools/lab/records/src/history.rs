//! A completed lease, as the history (`history.jsonl` in the stand's state
//! directory, written by `oer_tools_lab_arbiter::history`) keeps it: the
//! input of duration estimates and the status report.

use serde::{Deserialize, Serialize};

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
    pub balance_ms: i64,
    pub over: Vec<OwnerBalance>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OwnerBalance {
    pub owner: String,
    pub balance_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LeaseRecord {
    pub id: u64,
    pub owner: String,
    pub work: String,
    pub granted_unix: u64,
    pub released_unix: u64,
    pub outcome: LeaseOutcome,
    /// The held time charged to the owner.
    #[serde(default)]
    pub charged_ms: u64,
    /// The owner's balance at release.
    #[serde(default)]
    pub balance_after_ms: i64,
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
    pub fn duration_secs(&self) -> u64 {
        self.released_unix.saturating_sub(self.granted_unix)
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
