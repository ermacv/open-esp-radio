//! The PHY's port error and the production short delay.
//!
//! [`PhyTargetPortError`] is what a procedure's fault or a refused wait
//! becomes at the target port; [`RomShortDelay`] is the production settle.
//! Time is the caller's [`oer_portable_clock::Timer`], so neither Embassy nor
//! an RTOS becomes a dependency of the PHY crate; short settles are a
//! [`PhyShortDelay`].

use crate::wait::PhyShortDelay;

/// Production PHY delay provider: a named settle on the adopted rate's
/// counter.
#[derive(Clone, Copy, Debug, Default)]
pub struct RomShortDelay;

impl RomShortDelay {
    pub const MAX_MICROS: u32 = oer_portable_settle::SettleLimit::MAX.as_micros() as u32;

    pub fn settle<K: oer_portable_settle::SettleCounter + ?Sized>(
        counter: &K,
        limit: oer_portable_settle::SettleLimit,
    ) {
        oer_portable_settle::hold(oer_portable_settle::Settle::new(limit, counter));
    }
}

impl PhyShortDelay for crate::RomShortDelay {
    const MAX_MICROS: u32 = crate::RomShortDelay::MAX_MICROS;

    fn settle<K: oer_portable_settle::SettleCounter + ?Sized>(
        counter: &K,
        limit: oer_portable_settle::SettleLimit,
    ) {
        crate::RomShortDelay::settle(counter, limit);
    }
}

impl From<crate::wait::PhyWaitRefused> for PhyTargetPortError {
    fn from(refused: crate::wait::PhyWaitRefused) -> Self {
        match refused {
            crate::wait::PhyWaitRefused::Deadline => Self::DeadlineOverflow,
        }
    }
}

/// A procedure's fault at a port: a wait that ran out is its edge's
/// timeout, an answer outside the procedure's admission the hardware's
/// invariant. The record keeps which.
impl From<crate::fault::PhyFault> for PhyTargetPortError {
    fn from(fault: crate::fault::PhyFault) -> Self {
        match fault {
            crate::fault::PhyFault::AnalogBus
            | crate::fault::PhyFault::Pbus
            | crate::fault::PhyFault::FrequencyReady
            | crate::fault::PhyFault::EstimatorReady
            | crate::fault::PhyFault::SarReady
            | crate::fault::PhyFault::TxDcReady => Self::WaitRanOut,
            crate::fault::PhyFault::TemperatureDac => Self::HardwareInvariant,
        }
    }
}

/// A level that cannot fail is no port's failure.
impl From<core::convert::Infallible> for PhyTargetPortError {
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}

/// Failure while completing a finite target PHY hardware operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTargetPortError {
    WaitRanOut,
    HardwareInvariant,
    DeadlineOverflow,
}

impl oer_portable_diagnostics::DiagnosticPath for PhyTargetPortError {
    fn push_path(&self, path: &mut oer_portable_diagnostics::DiagPath) {
        path.name(match self {
            Self::WaitRanOut => "WaitRanOut",
            Self::HardwareInvariant => "HardwareInvariant",
            Self::DeadlineOverflow => "DeadlineOverflow",
        });
    }
}
