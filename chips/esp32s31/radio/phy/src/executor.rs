//! The PHY's waits.
//!
//! This module deliberately does not know how an ESP executor represents a
//! timer or interrupt future. The board integration owns that policy through
//! the wait vocabulary in [`wait`] and the delay it supplies to the target
//! procedures, so they run under Embassy, a custom interrupt executor, or a
//! test harness without importing an RTOS.

pub mod wait;

#[cfg(test)]
pub(crate) mod test_clock;
