//! The two clocks a decision of the queue takes at one moment.

use std::time::SystemTime;

/// One moment, on the clock that measures and on the one that names.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    /// The host's monotonic clock, from the service's start: how long a lease
    /// was held and a request waited is measured on it alone. A step of the
    /// wall clock ends no lease and charges nobody.
    pub run: oer_portable_time_values::Instant,
    /// The wall clock: what the records name a moment by, and the only
    /// measure of the time in which no service ran.
    pub wall: SystemTime,
}
