//! The step engine's failure as the port's.
use crate::{executor::step::Failure, target_executor::PhyTargetPortError};

pub(crate) fn port_error(error: Failure) -> PhyTargetPortError {
    match error {
        Failure::DeadlineOverflow => PhyTargetPortError::DeadlineOverflow,
        Failure::TimedOut => PhyTargetPortError::HardwareEdgeTimedOut,
        Failure::Binding => PhyTargetPortError::UnexpectedBinding,
    }
}
