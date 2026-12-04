//! A board, or the whole stand, an owner took out of service, as the
//! service's state keeps it (`oer_tools_lab_arbiter::maintenance` decides
//! what it refuses).

use serde::{Deserialize, Serialize};

/// The `mac` of a maintenance entry that takes the whole stand out of
/// service.
pub const STAND_SERVICE: &str = "stand";

/// One board, or the stand, out of service.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Maintenance {
    /// The board's MAC, or [`STAND_SERVICE`].
    pub mac: String,
    /// The only owner whose requests may claim the board.
    pub owner: String,
    pub reason: String,
    pub since_unix: u64,
    /// Fields a newer build wrote, kept when this build rewrites the record.
    #[serde(flatten)]
    pub unknown: crate::unknown::Unknown,
}
