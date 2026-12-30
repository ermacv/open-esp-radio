//! Protocol-neutral registration of the PHY's state.
//!
//! Registration needs only the shared-PHY registers and the timer. The
//! owner's `register` lends it the state in its place.

use super::{CalibrationAccess, PhyObserver, PhyState, registration::registration};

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
    R: crate::registers::SensorAccess + CalibrationAccess,
    O: PhyObserver,
{
    let mut channel = crate::channel::REGISTRATION_CHANNEL;
    match crate::measure::get(crate::measure::ASK_CHANNEL) {
        1 => channel.frequency = crate::analog::rfpll::table_frequency!(1),
        13 => channel.frequency = crate::analog::rfpll::table_frequency!(13),
        _ => {}
    }
    registration::<_, _, _>(timer, registers, &mut observer, state, channel).await?;
    // The registration's channel step tuned this channel.
    Ok(channel)
}
