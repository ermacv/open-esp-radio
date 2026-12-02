//! Current-archive RFPLL child execution through existing typed I2C bindings.
//!
//! These entries require an already exclusive PHY borrow. They do not stop
//! radio traffic, acquire a coex grant, or commit a tracking temperature.
//! [`envelope`] is the frequency-control entry and restoration around a
//! correction, which the tracking's executor runs between them.
//! Runtime execution polls I2C directly. The cooperative engine advances bus
//! commands while no peer or poll guard requires a yield, retaining partial
//! reads and masked writes between polls. It measures the
//! required 5-us minimum after the last capacitor write before status; the ROM
//! supplies only any remaining settle. Memory entries retain a whole read/write.
//! The entry settle remains 2 µs; direct I2C keeps its named 20-µs settle.

use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;

use crate::{
    analog::frequency::PhyFrequencyCapMemoryExternalBinding,
    executor::wait::PhyShortDelay,
    target_executor::PhyTargetPortError,
    tracking::rfpll::{self},
};

#[inline(always)]
pub(crate) fn complete_memory(
    registers: &mut impl SharedPhyAccess,
    action: crate::analog::frequency::PhyFrequencyCapMemoryAction,
) -> Result<crate::analog::frequency::PhyFrequencyCapMemoryCompletion, PhyTargetPortError> {
    let binding = PhyFrequencyCapMemoryExternalBinding::lower(action)
        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
    Ok(binding.execute_target(registers))
}

/// Synchronous entry/restoration around the sole correction await. It never
/// executes a correction action or constructs an always-ready child future.
pub(super) fn envelope<D: PhyShortDelay, K: oer_portable_settle::SettleCounter + ?Sized>(
    counter: &K,
    child: &mut rfpll::thermal::Transition,
    registers: &mut impl SharedPhyAccess,
    grant: &mut impl super::PhyGrantProtectPort,
    observer: &mut impl super::PhyTargetObserver,
) -> Result<(), PhyTargetPortError> {
    use oer_chips_esp32s31_hal::radio::phy::frequency;
    use rfpll::thermal::{Action, Completion};
    loop {
        let action = child.action();
        let completion = match action {
            Action::Correct(_) | Action::Complete(_) => return Ok(()),
            Action::SetGrantProtect { enabled } => {
                grant.set_grant_protect(enabled)?;
                Completion::GrantProtectSet { enabled }
            }
            Action::SelectSoftwareControl => {
                frequency::set_baseband_mode(
                    registers,
                    oer_chips_esp32s31_hal::types::BasebandMode::Calibration,
                );
                Completion::SoftwareControlSelected
            }
            Action::Settle => {
                D::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
                Completion::Settled
            }
            Action::ObserveBoundary => {
                frequency::observe_software_frequency_boundary(registers);
                Completion::BoundaryObserved
            }
            Action::RestoreHardwareControl => {
                frequency::set_baseband_mode(
                    registers,
                    oer_chips_esp32s31_hal::types::BasebandMode::Idle,
                );
                Completion::HardwareControlRestored
            }
        };
        if let Some((operation, event)) = crate::tracking::observation::rfpll_hold_edge(action) {
            observer.tracking_operation(operation, event);
        }
        child
            .advance(completion)
            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
    }
}
