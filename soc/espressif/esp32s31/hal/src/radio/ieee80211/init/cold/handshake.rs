//! The cold MAC handshake.

use oer_ip_espressif_wifi_mac_block::{ColdStart, Mac};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

/// The wait between two samples of the ready edge.
pub const MAC_COLD_HANDSHAKE_RESAMPLE: Duration = Duration::from_micros(10);

/// The deadline the apps give the ready edge; the vendor waits forever.
pub const MAC_COLD_HANDSHAKE_DEADLINE: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacColdStartError {
    HandshakeTimedOut {
        /// Number of not-ready observations before the deadline.
        samples: u32,
        /// Caller-provided deadline, counted from the request.
        deadline: Duration,
    },
    /// The timer cannot express the deadline or a resample wait.
    TimerOverflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacColdStartOutcome {
    /// Number of not-ready observations before the ready edge.
    pub handshake_samples: u32,
    /// Total hardware observations, including the final ready edge.
    pub handshake_observations: u32,
}

/// Request the cold start, sample the ready edge once, then again after each
/// [`MAC_COLD_HANDSHAKE_RESAMPLE`] wait on `timer` until `deadline` has
/// passed.
///
/// SOURCE: complete pinned `libpp[hal_mac.o]::hal_init`, offsets
/// `0x00..0x3a`; the vendor waits forever for the ready edge.
///
/// One sample always occurs; a not-ready sample at or past the deadline
/// times the handshake out. The vendor's interrupt cleanup after the ready
/// edge (mask and clear every MAC event) is the radio interrupt handler's:
/// it keeps the MAC's banks masked between epochs and clears them when it
/// activates one.
pub(crate) async fn run_cold_handshake<P: Placement, T: Timer>(
    mac: &mut Mac<P>,
    timer: &T,
    deadline: Duration,
) -> Result<MacColdStartOutcome, MacColdStartError> {
    mac.request_cold_start();
    let end = timer
        .deadline_after(deadline)
        .map_err(|_| MacColdStartError::TimerOverflow)?;
    let mut samples = 0_u32;
    while mac.cold_start() == ColdStart::Pending {
        samples = samples.saturating_add(1);
        if timer.now() >= end {
            return Err(MacColdStartError::HandshakeTimedOut { samples, deadline });
        }
        timer
            .wait_for(MAC_COLD_HANDSHAKE_RESAMPLE)
            .await
            .map_err(|_| MacColdStartError::TimerOverflow)?;
    }
    Ok(MacColdStartOutcome {
        handshake_samples: samples,
        handshake_observations: samples.saturating_add(1),
    })
}
