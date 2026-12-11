//! Stopping another owner's lease on request.
//!
//! `cargo stand preempt ID --reason TEXT` marks the holder of lease `ID` as
//! preempted, which stops charging its owner from that moment; the service
//! then stops the lease's operations and tells its client why. The lease's
//! history record names who preempted it and why.

use crate::state::Holder;

/// The time to charge `holder`'s lease: up to its preemption, when it was
/// preempted, else `held_ms`.
pub(crate) fn charged_ms(holder: &Holder, held_ms: u64) -> u64 {
    holder.preempted.as_ref().map_or(held_ms, |preemption| {
        preemption
            .unix_ms
            .saturating_sub(holder.granted_unix.saturating_mul(1000))
            .min(held_ms)
    })
}
