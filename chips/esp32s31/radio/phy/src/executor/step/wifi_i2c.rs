//! The T3 family: its two field writes, whole, and the semantic commit.
use super::Failure;
use crate::tracking::{
    i2c::{PhyWifiI2cTrackingAction, PhyWifiI2cTrackingCompletion},
    parameters::{PhyParamTrackingCompletion, PhyParamTrackingWifiI2cTransition},
};

/// Write the band's fields and commit it; a write that ran out is written
/// to the record and leaves the band uncommitted.
pub(crate) fn run_param_wifi_i2c<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    mut child: PhyParamTrackingWifiI2cTransition<'_>,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
) -> Result<PhyParamTrackingCompletion, Failure> {
    // Two writes, then the commit; one turn more is the transition's error.
    for _ in 0..3 {
        match child.action() {
            PhyWifiI2cTrackingAction::Complete(_) => {
                return child.commit().map_err(|_| Failure::Binding);
            }
            PhyWifiI2cTrackingAction::WriteField(value) => {
                crate::analog::i2c::write_field(
                    counter,
                    registers,
                    value,
                    child.record_mut(),
                    crate::record::WaitSite::TrackingField,
                )
                .map_err(|_| Failure::TimedOut)?;
                child
                    .advance(PhyWifiI2cTrackingCompletion::FieldWritten)
                    .map_err(|_| Failure::Binding)?;
            }
        }
    }
    Err(Failure::Binding)
}
