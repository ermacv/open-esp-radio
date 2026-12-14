//! Protocol-neutral registration of the PHY's state.
//!
//! Registration needs only the shared-PHY registers and the timer. The
//! owner's `register` lends it the state in its place.

use super::{
    PhyInitializationAccess, PhyShortDelay, PhyState, PhyTargetObserver, TargetCompleter,
    registration::{PhyRegisterFailed, registration},
};

/// Run the registration over `state`, which its owner's place holds, on
/// the registration's channel, the vendor's 11, which it answers once tuned.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register_state<R, D, O>(
    timer: &(
         impl oer_portable_clock::Timer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    registers: &mut R,
    state: &mut PhyState,
    mut observer: O,
) -> Result<crate::channel::ChannelRequest, PhyRegisterFailed>
where
    R: oer_chips_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    // The HAL begins the registration's epoch before its first hardware edge.
    registers.begin_registration();
    match registration(
        &TargetCompleter::<D, _>::new(timer),
        registers,
        &mut observer,
        state,
        crate::channel::REGISTRATION_CHANNEL,
    )
    .await
    {
        // The registration's channel step tuned this channel.
        Ok(Ok(())) => Ok(crate::channel::REGISTRATION_CHANNEL),
        Ok(Err(failure)) => Err(PhyRegisterFailed::Radio(failure)),
        Err(error) => Err(PhyRegisterFailed::Port(error)),
    }
}
