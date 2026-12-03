//! T7's dated terminal commit. Observers run after the read has returned.
use crate::{
    analog::temperature::PhyTemperatureOutcome,
    executor::step::Failure,
    target_executor::PhyTargetPortError,
    tracking::parameters::{PhyParamTrackingCompletion, PhyParamTrackingTemperatureTransition},
};

/// The tracking pass's temperature read, whole, dated by `clock`; a fault
/// leaves the child uncommitted and the record keeps
/// [`crate::record::WaitSite::TrackingTemperature`].
pub(super) fn temperature<
    K: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally
        + ?Sized,
>(
    clock: &K,
    mut child: PhyParamTrackingTemperatureTransition<'_>,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
) -> Result<(PhyParamTrackingCompletion, PhyTemperatureOutcome), PhyTargetPortError> {
    let started = clock.now().as_micros();
    let outcome = crate::analog::temperature::temperature(
        clock,
        registers,
        child.record_mut(),
        crate::record::WaitSite::TrackingTemperature,
    )?;
    let completion = child.commit_observed(outcome, Some(started), Some(clock.now().as_micros()));
    Ok((completion, outcome))
}
pub(crate) fn port_error(error: Failure) -> PhyTargetPortError {
    match error {
        Failure::Target(error) => error,
        Failure::DeadlineOverflow => PhyTargetPortError::DeadlineOverflow,
        Failure::TimedOut => PhyTargetPortError::HardwareEdgeTimedOut,
        Failure::Binding => PhyTargetPortError::UnexpectedBinding,
    }
}
