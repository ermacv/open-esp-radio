//! The MAC's cold preparation with its wait: the HAL's three parts ([`ResetMac::begin_cold_start`],
//! [`StartingMac::look`](oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::StartingMac::look),
//! [`ReadyMac::configure`](oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ReadyMac::configure)),
//! and between the first two the time that its caller gives the ready edge.

use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    client::{HaltedMac, PreparedMac, ResetMac},
    init::{MacColdSources, MacColdStartConfig, Started},
    registers::{MacPlacement, WifiRxDmaRegisters},
};

/// The wait between two looks at the ready edge.
const BETWEEN_LOOKS: Duration = Duration::from_micros(10);

/// Why the MAC did not come out prepared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotReady {
    /// Its ready edge was not there at the deadline.
    NoEdge,
    /// The clock cannot hold the deadline, or the instant of the next look.
    Clock,
}

/// Prepare the MAC: asked to start, looked at once and then every 10 us, configured as `config` says
/// once it is ready. `deadline` counts from the request, and one look always comes; the vendor waits
/// forever.
///
/// # Errors
///
/// Why it is not prepared, with the MAC given up: its way home is its block's reset.
pub async fn prepare<M: MacPlacement, S: MacColdSources, T: Timer>(
    mac: ResetMac<M>,
    walker: &mut WifiRxDmaRegisters<M>,
    platform: &mut S,
    config: MacColdStartConfig,
    (timer, deadline): (&T, Duration),
) -> Result<PreparedMac<M>, (HaltedMac<M>, NotReady)> {
    let mut starting = mac.begin_cold_start(walker);
    let Ok(end) = timer.deadline_after(deadline) else {
        return Err((starting.give_up(), NotReady::Clock));
    };
    loop {
        starting = match starting.look() {
            Started::Ready(ready) => return Ok(ready.configure(walker, platform, config)),
            Started::Pending(starting) => starting,
        };
        if timer.now() >= end {
            return Err((starting.give_up(), NotReady::NoEdge));
        }
        if timer.wait_for(BETWEEN_LOOKS).await.is_err() {
            return Err((starting.give_up(), NotReady::Clock));
        }
    }
}

#[cfg(test)]
mod tests;
