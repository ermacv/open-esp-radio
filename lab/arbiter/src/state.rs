//! The shared queue and the lease holders.

use serde::{Deserialize, Serialize};

use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime},
};

use oer_lab_records::{claims::Claim, moments, spans};

use crate::{balance::Balance, process::ProcessIdentity};

/// Schema 4 is the LAB service's: readiness and maintenance with the queue.
pub(crate) const STATE_SCHEMA: u32 = 4;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct State {
    pub(crate) schema: u32,
    pub(crate) next_id: u64,
    pub(crate) queue: Vec<Ticket>,
    pub(crate) holders: Vec<Holder>,
    /// Every recently active owner's balance; see [`crate::balance`].
    #[serde(default)]
    pub(crate) balances: BTreeMap<String, Balance>,
    /// When the balances were last advanced; none before the first
    /// settlement, which the file tells as 0.
    #[serde(default, rename = "settled_unix_ms", with = "settled")]
    pub(crate) settled: Option<SystemTime>,
    /// The readiness of every stateful resource the service has seen.
    #[serde(default)]
    pub(crate) readiness: BTreeMap<String, oer_lab_records::readiness::Readiness>,
    /// Boards, or the stand, an owner took out of service.
    #[serde(default)]
    pub(crate) maintenance: Vec<oer_lab_records::maintenance::Maintenance>,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub(crate) unknown: oer_lab_records::unknown::Unknown,
}

impl Default for State {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA,
            next_id: 1,
            queue: Vec::new(),
            holders: Vec::new(),
            balances: BTreeMap::new(),
            settled: None,
            readiness: BTreeMap::new(),
            maintenance: Vec::new(),
            unknown: oer_lab_records::unknown::Unknown::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Ticket {
    pub(crate) id: u64,
    pub(crate) owner: String,
    pub(crate) work: String,
    /// Expected duration from earlier leases, for waiting-time estimates
    /// only; never a limit.
    #[serde(default, rename = "estimate_secs", with = "spans::seconds")]
    pub(crate) estimate: Duration,
    pub(crate) process: ProcessIdentity,
    #[serde(rename = "enqueued_unix", with = "moments::seconds")]
    pub(crate) enqueued: SystemTime,
    pub(crate) claims: Vec<Claim>,
    /// Boards of which one is taken beside the claims: chosen as it is granted, and among the claims from then on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) one_of: Vec<Claim>,
    /// Maintenance goes before every ordinary request.
    #[serde(default, skip_serializing_if = "Priority::is_ordinary")]
    pub(crate) priority: Priority,
    /// The HIL run the lease executes, when a runner requested it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) run: Option<String>,
    /// HIL scenarios the lease executes, for per-scenario estimates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) scenarios: Vec<String>,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub(crate) unknown: oer_lab_records::unknown::Unknown,
}

/// How a request is ordered against the others.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    /// Served by its owner's balance.
    #[default]
    Ordinary,
    /// Stand maintenance, such as a fixture software installation: served
    /// before every ordinary request, and it preempts the holders it
    /// conflicts with.
    Maintenance,
}

impl Priority {
    fn is_ordinary(&self) -> bool {
        *self == Self::Ordinary
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Holder {
    pub(crate) ticket: Ticket,
    /// Exported to commands inside the lease, which then join it.
    pub(crate) token: String,
    #[serde(rename = "granted_unix", with = "moments::seconds")]
    pub(crate) granted: SystemTime,
    /// How long it is held, up to the state's last settlement; none yet in a
    /// state of a build that did not keep it.
    #[serde(default, rename = "held_ms", with = "spans::millis")]
    pub(crate) held: Duration,
    /// The part of that charged to its owner: up to its preemption.
    #[serde(default, rename = "charged_ms", with = "spans::millis")]
    pub(crate) charged: Duration,
    /// The balances the grant was decided by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<oer_lab_records::history::GrantReason>,
    /// Set once `cargo stand preempt` stopped the lease; it is charged no
    /// longer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) preempted: Option<oer_lab_records::preempt::Preemption>,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub(crate) unknown: oer_lab_records::unknown::Unknown,
}

/// The last settlement in the state's file: 0 before the first.
mod settled {
    use std::time::SystemTime;

    use oer_lab_records::moments::millis;
    use serde::{Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        at: &Option<SystemTime>,
        out: S,
    ) -> Result<S::Ok, S::Error> {
        out.serialize_u64(at.map_or(0, millis::of))
    }

    pub(super) fn deserialize<'a, D: Deserializer<'a>>(
        from: D,
    ) -> Result<Option<SystemTime>, D::Error> {
        millis::deserialize(from).map(|at| (at != SystemTime::UNIX_EPOCH).then_some(at))
    }
}

/// Why a state file of another schema cannot be read. The arbiter reads one
/// schema: a newer state needs a newer checkout, and an older one is never
/// converted, so the operator drains or resets it.
pub(crate) fn unreadable(path: &std::path::Path, schema: &serde_json::Value) -> String {
    let path = path.display();
    match schema.as_u64() {
        Some(schema) if schema > u64::from(STATE_SCHEMA) => format!(
            "HIL arbiter state {path} has schema {schema}; this checkout reads schema \
             {STATE_SCHEMA}. Update the checkout"
        ),
        _ => format!(
            "HIL arbiter state {path} has schema {schema}; this checkout reads only schema \
             {STATE_SCHEMA} and does not convert older states. Let the checkouts that hold or \
             wait for the stand finish, then remove {path} to reset the queue"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_of_another_schema_names_its_remedy() {
        let path = std::path::Path::new("/stand/state.json");
        let older = unreadable(path, &serde_json::json!(1));
        assert!(older.contains("does not convert"), "{older}");
        assert!(older.contains("remove /stand/state.json"), "{older}");
        assert!(unreadable(path, &serde_json::Value::Null).contains("does not convert"));
        let newer = unreadable(path, &serde_json::json!(STATE_SCHEMA + 1));
        assert!(newer.contains("Update the checkout"), "{newer}");
    }
}
