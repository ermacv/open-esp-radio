//! The PHY's port error.
//!
//! [`PhyTargetPortError`] is what a procedure's fault or a refused wait
//! becomes at the target port.

impl From<crate::wait::PhyWaitRefused> for PhyTargetPortError {
    fn from(_: crate::wait::PhyWaitRefused) -> Self {
        Self
    }
}

/// A procedure's fault at a port: the record keeps its site and cause.
impl From<crate::fault::PhyFault> for PhyTargetPortError {
    fn from(_: crate::fault::PhyFault) -> Self {
        Self
    }
}

/// A level that cannot fail is no port's failure.
impl From<core::convert::Infallible> for PhyTargetPortError {
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}

/// A target PHY hardware operation did not end: a wait ran out, an
/// answer lay outside what the procedure admits, or a wait was refused.
/// Which, and where, is the PHY's record's ([`crate::record::PhyRecord`]),
/// written where it happened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTargetPortError;
