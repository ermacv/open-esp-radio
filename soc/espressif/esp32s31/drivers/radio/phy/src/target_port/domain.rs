//! Protocol-neutral registration of the PHY's state.
//!
//! Registration needs only the shared-PHY registers and the timer. The
//! owner's `register` lends it the state in its place.

use super::{PhyInitializationAccess, PhyObserver, PhyState, registration::registration};

/// Run the registration over `state`, which its owner's place holds, on
/// the registration's channel, the vendor's 11, which it answers once tuned.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register_state<R, O>(
    timer: &(
         impl oer_portable_time_contracts_clock::Timer
         + oer_portable_time_contracts_settle::SettleCounter
         + crate::wait::WaitTally
     ),
    registers: &mut R,
    state: &mut PhyState,
    mut observer: O,
) -> Result<crate::channel::ChannelRequest, crate::fault::PhyFault>
where
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
    O: PhyObserver,
{
    // The HAL begins the registration's epoch before its first hardware edge.
    registers.begin_registration();
    registration::<_, _, _>(
        timer,
        registers,
        &mut observer,
        state,
        crate::channel::REGISTRATION_CHANNEL,
    )
    .await?;
    // The registration's channel step tuned this channel.
    Ok(crate::channel::REGISTRATION_CHANNEL)
}
