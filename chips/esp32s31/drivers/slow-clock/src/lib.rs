#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! RC_SLOW's measurement against the crystal, set up once by the bootstrap:
//! timer group zero's frequency counter counts the crystal's cycles over
//! a number of RC_SLOW's cycles.
//!
//! [`measure`] is lent the counter and its target word and, in the
//! vendor's order:
//! 1. ends a periodic calculation the earlier stage left running, and
//!    waits for its end;
//! 2. selects RC_SLOW, undivided ([`CalibrationClock::select_rc_slow`]);
//! 3. starts one count over the profile's cycles, with the profile's
//!    timeout ([`FrequencyCounter::start`]), and waits for its end.
//!
//! The scope's end takes the two levels down in the reverse of their
//! set-up, the vendor's order: the start cleared, then the divider and
//! the target. A count that did not end is refused after that.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:100-149`
//! (`rtc_clk_cal_internal`), which polls both ends without a limit; the
//! bounds are the profile's.

#[cfg(test)]
extern crate std;

pub use oer_chips_esp32s31_ip_hp_sys_clkrst_block::CalibrationClock;
pub use oer_chips_esp32s31_ip_timg_block::FrequencyCounter;
use oer_chips_esp32s31_ip_timg_block::{Count, Mode};
use oer_chips_family_boot::{
    slow_clock::{Hertz, SlowClockFailure, SlowClockRate},
    wait::{BootDeadline, BootWait, WaitFailure},
};
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;

#[cfg(test)]
mod tests;

/// The measurement's policy: the crystal counted, the slow cycles a count
/// runs over and the crystal cycles after which the counter gives up, and
/// the two waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    crystal: Hertz,
    cycles: U32<15>,
    timeout: U32<25>,
    end_periodic: BootWait,
    count: BootWait,
}

impl Profile {
    /// The profile counting `cycles` of RC_SLOW against `crystal`. The
    /// counter's timeout is the cycles shifted left by ten, the vendor's
    /// for every clock but the 32 kHz crystal: fifteen bits shifted by ten
    /// fit the field's twenty-five.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:26` (`CLK_CAL_TIMEOUT_THRES`).
    pub const fn new(
        crystal: Hertz,
        cycles: U32<15>,
        end_periodic: BootWait,
        count: BootWait,
    ) -> Self {
        Self {
            crystal,
            cycles,
            timeout: U32::<25>::field::<0>(cycles.place::<10>(0)),
            end_periodic,
            count,
        }
    }

    /// The slow cycles a count runs over.
    pub const fn cycles(&self) -> U32<15> {
        self.cycles
    }

    /// The crystal cycles after which the counter ends a count.
    pub const fn timeout(&self) -> U32<25> {
        self.timeout
    }

    /// The wait for the count, bounded past the counter's own timeout.
    pub const fn count_wait(&self) -> BootWait {
        self.count
    }

    /// The wait for a periodic calculation's end.
    pub const fn end_periodic_wait(&self) -> BootWait {
        self.end_periodic
    }
}

/// Why a measurement ended without its rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeasureFailure {
    /// A wait passed its bound or the boot's deadline.
    Wait(WaitFailure),
    /// The count ended without a rate.
    Count(SlowClockFailure),
}

/// Measure RC_SLOW: end a periodic calculation that runs, select RC_SLOW,
/// count, and take the count and the selection down whether the count
/// ended or not.
///
/// # Errors
///
/// [`MeasureFailure::Wait`]: a wait passed its bound or the deadline;
/// [`MeasureFailure::Count`]: the counter's own timeout, or a count that
/// gives no rate.
pub fn measure<P: Placement, Q: Placement, C: Clock + ?Sized>(
    counter: &mut FrequencyCounter<P>,
    clock: &mut CalibrationClock<Q>,
    profile: &Profile,
    deadline: &BootDeadline<'_, C>,
) -> Result<SlowClockRate, MeasureFailure> {
    if counter.mode() == Mode::Periodic {
        counter.end_periodic();
        deadline
            .poll(profile.end_periodic, || match counter.count() {
                Count::Running => None,
                Count::Ready(_) | Count::TimedOut => Some(()),
            })
            .map_err(MeasureFailure::Wait)?;
    }
    // The count inside the selection: the count's end clears the start,
    // then the selection's end writes the divider and the target.
    let counted = clock.select_rc_slow().during(|| {
        let counting = counter.start(profile.cycles, profile.timeout);
        deadline.poll(profile.count, || match counting.count() {
            Count::Ready(cycles) => Some(Ok(cycles)),
            Count::TimedOut => Some(Err(SlowClockFailure::Timeout)),
            Count::Running => None,
        })
    });
    let crystal_cycles = counted
        .map_err(MeasureFailure::Wait)?
        .map_err(MeasureFailure::Count)?;
    SlowClockRate::counted(profile.crystal, profile.cycles, crystal_cycles)
        .map_err(MeasureFailure::Count)
}
