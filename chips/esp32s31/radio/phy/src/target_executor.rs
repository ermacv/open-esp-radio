//! ESP32-S31 target executors for finite PHY hardware edges.
//!
//! The recovered PHY transitions describe what must happen, while this module
//! owns the common polling contract for the target. Time is the caller's
//! [`oer_portable_cooperate::CooperativeTimer`], so neither Embassy nor an RTOS becomes a dependency of
//! the PHY crate; short settles are a [`PhyShortDelay`].

use crate::executor::wait::PhyShortDelay;

use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;

/// `phy_chip_i2c_readReg`: one byte, the analog bus's read transaction, its
/// one poll an observation settle on `clock` (20 µs at most; the close and
/// the write-back reach it from the take-down, whose timer has no tally).
///
/// # Errors
///
/// The command's wait ran out: its edge's timeout.
#[inline]
pub(crate) fn read_i2c_direct<C: oer_portable_settle::SettleCounter + ?Sized>(
    clock: &C,
    registers: &mut impl SharedPhyAccess,
    byte: crate::analog::i2c::Byte,
) -> Result<u8, PhyTargetPortError> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::read_byte(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        byte,
        crate::executor::wait::poll::observation_settle(clock),
    )
    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)
}

/// `phy_chip_i2c_writeReg`: one byte, the analog bus's write transaction,
/// its two polls an observation settle each on `clock` (40 µs at most).
///
/// # Errors
///
/// A wait ran out: its edge's timeout.
#[inline]
pub(crate) fn write_i2c_direct<C: oer_portable_settle::SettleCounter + ?Sized>(
    clock: &C,
    registers: &mut impl SharedPhyAccess,
    byte: crate::analog::i2c::Byte,
    value: u8,
) -> Result<(), PhyTargetPortError> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::write_byte(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        byte,
        value,
        crate::executor::wait::poll::observation_settle(clock),
    )
    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)
}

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

impl From<crate::executor::wait::PhyWaitRefused> for PhyTargetPortError {
    fn from(refused: crate::executor::wait::PhyWaitRefused) -> Self {
        match refused {
            crate::executor::wait::PhyWaitRefused::Deadline => Self::DeadlineOverflow,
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
            | crate::fault::PhyFault::TxDcReady => Self::HardwareEdgeTimedOut,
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
    HardwareEdgeTimedOut,
    HardwareCapabilityUnavailable,
    HardwareInvariant,
    RfOperationLimit,
    UnexpectedBinding,
    DeadlineOverflow,
}

impl oer_portable_diagnostics::DiagnosticPath for PhyTargetPortError {
    fn push_path(&self, path: &mut oer_portable_diagnostics::DiagPath) {
        path.name(match self {
            Self::HardwareEdgeTimedOut => "HardwareEdgeTimedOut",
            Self::HardwareCapabilityUnavailable => "HardwareCapabilityUnavailable",
            Self::HardwareInvariant => "HardwareInvariant",
            Self::RfOperationLimit => "RfOperationLimit",
            Self::UnexpectedBinding => "UnexpectedBinding",
            Self::DeadlineOverflow => "DeadlineOverflow",
        });
    }
}

// An I2C binding whose completion names its own timeout ends an exhausted
// wait with that completion; the others end it with the executor error.

// RX gain I2C command loop, using the immediate status observations in rev0
// phy_chip_i2c_readReg_org / phy_chip_i2c_writeReg. No settle is specified
// between command publication and status reads. Publication and terminal
// recognition share one named settle.
