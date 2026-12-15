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
