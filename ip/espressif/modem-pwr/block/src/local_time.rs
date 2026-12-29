//! The MAC's local time.

use oer_portable_machine_mmio::{Placement, Shut, StandsOn};
use oer_portable_time_values::CounterRate;
use oer_portable_values_counter::{Hertz, Reading};

use crate::registers::{LocalTime, clocks};

/// The Wi-Fi MAC's free-running counter, which wraps at 32 bits, some 71 minutes: what
/// [`MacLocalTime`] reads and a receive header's time is a reading of.
#[derive(Clone, Copy, Debug)]
pub enum MacTime {}

/// SOURCE(esp32s31): HIL_OPEN_MAC_LOCAL_TIME_RATE_2026_10_03.
pub const MAC_TIME_RATE: CounterRate<MacTime> = CounterRate::new(Hertz::constant::<1_000_000>());

/// The read of the free-running Wi-Fi MAC local-time counter: its owner's, which an open MAC asks for
/// it. Behind a closed clock the word is no time.
pub struct MacLocalTime<P: Placement>(Shut<LocalTime<P>, clocks::Wifi>);

impl<P: Placement> MacLocalTime<P> {
    /// Own the counter's read. No MMIO.
    pub const fn new(part: Shut<LocalTime<P>, clocks::Wifi>) -> Self {
        Self(part)
    }

    /// The counter now, its clock on as `clocks` shows.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WAIT_I2C_SDM_STABLE, BLOB_LIBPP_MAC_LOCAL_TIME.
    pub fn now<C>(&self, clocks: &C) -> Reading<MacTime>
    where
        P: StandsOn<clocks::Wifi, C>,
    {
        Reading::new(self.0.read(clocks).read_counter().value())
    }
}
