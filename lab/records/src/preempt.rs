//! Who stopped another owner's lease on request (`cargo stand preempt ID
//! --reason TEXT`), as the lease's history record names it.

use serde::{Deserialize, Serialize};

/// Who stopped a lease, why and when.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Preemption {
    pub by: String,
    pub reason: String,
    #[serde(rename = "unix_ms", with = "crate::moments::millis")]
    pub at: std::time::SystemTime,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub unknown: crate::unknown::Unknown,
}
