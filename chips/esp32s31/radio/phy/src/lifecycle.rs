//! Whole-PHY power lifecycle recovered from the current ESP32-S31 library.
//!
//! Physical RF close is independent of protocol-client bookkeeping. A caller
//! may execute it only after the last client has been released and every
//! protocol hardware engine has crossed its stopped boundary.

use crate::analog::i2c::analog_i2c;

/// One ordered edge in complete current-vendor `phy_close_rf`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyRfCloseOperation {
    EnterCritical,
    DisableHardwareFrequencyControl,
    SettleOneMicrosecond,
    DisableAgc,
    ClearBasebandControl,
    WriteI2c {
        byte: crate::analog::i2c::Byte,
        value: u8,
    },
    PowerOffRfCircuits,
    ClearImmediateClockPower,
    CloseFrontendBasebandClocks,
    EnableBbpllCalibration,
    ExitCritical,
}

/// Exact default-profile close graph after the vendor's pre-close temperature
/// observation. The S31 critical-section callbacks are empty functions, but
/// their boundaries remain explicit so a future implementation cannot move
/// physical work across them accidentally.
pub(crate) const PHY_RF_CLOSE_OPERATIONS: [PhyRfCloseOperation; 13] = [
    PhyRfCloseOperation::EnterCritical,
    PhyRfCloseOperation::DisableHardwareFrequencyControl,
    PhyRfCloseOperation::DisableAgc,
    PhyRfCloseOperation::ClearBasebandControl,
    PhyRfCloseOperation::SettleOneMicrosecond,
    PhyRfCloseOperation::WriteI2c {
        byte: routed_byte!(analog_i2c::bbtop::rf_close_control::ADDRESS),
        value: 0x07,
    },
    PhyRfCloseOperation::PowerOffRfCircuits,
    PhyRfCloseOperation::ClearImmediateClockPower,
    PhyRfCloseOperation::CloseFrontendBasebandClocks,
    PhyRfCloseOperation::EnableBbpllCalibration,
    PhyRfCloseOperation::WriteI2c {
        byte: routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p6::ADDRESS),
        value: 0x77,
    },
    PhyRfCloseOperation::WriteI2c {
        byte: routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p1_pvt::ADDRESS),
        value: 0x77,
    },
    PhyRfCloseOperation::ExitCritical,
];

/// Drive the complete close graph through one target-owned operation port.
///
/// The caller supplies the hardware binding. Returning an error stops before
/// every later edge: no cleanup is invented after an ambiguous write, and
/// the PHY's core, dropped with the error, takes the PHY down.
pub(crate) fn drive_rf_close<E>(
    mut execute: impl FnMut(PhyRfCloseOperation) -> Result<(), E>,
) -> Result<(), E> {
    for operation in PHY_RF_CLOSE_OPERATIONS {
        execute(operation)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_driver_observes_the_complete_critical_section() {
        let mut trace = std::vec::Vec::new();
        drive_rf_close::<core::convert::Infallible>(|operation| {
            trace.push(operation);
            Ok(())
        })
        .unwrap();

        assert_eq!(trace.len(), PHY_RF_CLOSE_OPERATIONS.len());
        assert_eq!(trace.first(), Some(&PhyRfCloseOperation::EnterCritical));
        assert_eq!(trace.last(), Some(&PhyRfCloseOperation::ExitCritical));
        assert_eq!(
            trace
                .iter()
                .filter(|operation| matches!(operation, PhyRfCloseOperation::SettleOneMicrosecond))
                .count(),
            1
        );
        assert_eq!(
            trace
                .iter()
                .filter(|operation| matches!(operation, PhyRfCloseOperation::WriteI2c { .. }))
                .count(),
            3
        );
    }

    #[test]
    fn close_driver_stops_at_the_first_failed_hardware_edge() {
        let mut trace = std::vec::Vec::new();
        let result = drive_rf_close(|operation| {
            trace.push(operation);
            if operation == PhyRfCloseOperation::DisableAgc {
                Err("agc-write-failed")
            } else {
                Ok(())
            }
        });

        assert_eq!(result, Err("agc-write-failed"));
        assert_eq!(trace.last(), Some(&PhyRfCloseOperation::DisableAgc));
        assert!(!trace.contains(&PhyRfCloseOperation::ClearBasebandControl));
    }
}
