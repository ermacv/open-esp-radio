//! RC_SLOW's measurement against the crystal, by the bootstrap once and by a sleep before each:
//! timer group zero's frequency counter counts the crystal's cycles over
//! a number of RC_SLOW's cycles.
//!
//! [`measure`] is lent the counter and its target word and, in the
//! vendor's order:
//! 1. ends a periodic calculation the earlier stage left running, and
//!    waits for its end;
//! 2. selects RC_SLOW, undivided ([`CalibrationClock::select_rc_slow`]);
//! 3. starts one count over the profile's cycles, with the profile's
//!    timeout ([`FrequencyCounter::start`]), lets the time of it pass, and then waits for its end.
//!    The end and the value of the count before stand behind a start: read at once, they are taken
//!    for this one's (HW_S31_COUNT_BEFORE_STANDS_20270102).
//!
//! The scope's end takes the two levels down in the reverse of their
//! set-up, the vendor's order: the start cleared, then the divider and
//! the target. A count that did not end is refused after that.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:100-149`
//! (`rtc_clk_cal_internal`), which polls both ends without a limit; the
//! bounds are the profile's.

pub use oer_ip_espressif_timg_block::FrequencyCounter;
use oer_ip_espressif_timg_block::{Count, Mode};
pub use oer_ip_espressif_timg_block::{CountedCycles, CrystalCycles};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Deadlines;
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CalibrationClock;
use oer_soc_espressif_family_boot::{
    slow_clock::{Counted, SlowClockFailure, SlowClockRate},
    wait::{BootDeadline, BootWait, WaitFailure},
};

#[cfg(test)]
mod tests;

/// The measurement's policy: the crystal counted, the slow cycles a count
/// runs over and the crystal cycles after which the counter gives up, the
/// highest rate that is one, and the two waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    crystal: Hertz,
    cycles: CountedCycles,
    timeout: CrystalCycles,
    highest: Hertz,
    end_periodic: BootWait,
    runs: BootWait,
    count: BootWait,
}

impl Profile {
    /// The profile counting `cycles` of RC_SLOW against `crystal`. The
    /// counter's timeout is the cycles shifted left by ten, the vendor's
    /// for every clock but the 32 kHz crystal: fifteen bits shifted by ten
    /// fit the field's twenty-five.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:26` (`CLK_CAL_TIMEOUT_THRES`).
    ///
    /// That timeout is the lowest rate a count can say. A count that says
    /// more than `highest` is wrong, and is refused.
    ///
    /// `runs` is the time of the count at the rate that the vendor reckons with. No look is taken before it
    /// has passed.
    ///
    /// SOURCE: ESP-IDF b30ad8ba `rtc_time.c:124-132` (`us_time_estimate`), `clk_tree_defs.h:56` (136 kHz).
    pub const fn new(
        crystal: Hertz,
        CountedCycles(cycles): CountedCycles,
        highest: Hertz,
        end_periodic: BootWait,
        runs: BootWait,
        count: BootWait,
    ) -> Self {
        Self {
            crystal,
            cycles: CountedCycles(cycles),
            timeout: CrystalCycles(U32::<25>::field::<0>(cycles.place::<10>(0))),
            highest,
            end_periodic,
            runs,
            count,
        }
    }

    /// The slow cycles a count runs over.
    pub const fn cycles(&self) -> CountedCycles {
        self.cycles
    }

    /// The crystal cycles after which the counter ends a count.
    pub const fn timeout(&self) -> CrystalCycles {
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
/// gives no rate or one above the profile's highest.
pub fn measure<P: Placement, Q: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    counter: &mut FrequencyCounter<P>,
    clock: &mut CalibrationClock<Q>,
    profile: &Profile,
    deadline: &BootDeadline<'_, C, D>,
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
        deadline.hold(profile.runs)?;
        deadline.poll(profile.count, || match counting.count() {
            Count::Ready(cycles) => Some(Ok(cycles)),
            Count::TimedOut => Some(Err(SlowClockFailure::Timeout)),
            Count::Running => None,
        })
    });
    let crystal_cycles = counted
        .map_err(MeasureFailure::Wait)?
        .map_err(MeasureFailure::Count)?;
    let rate = SlowClockRate::counted(
        profile.crystal,
        Counted {
            slow: profile.cycles.0,
            crystal: crystal_cycles.0,
        },
    )
    .map_err(MeasureFailure::Count)?;
    if rate.rate() > profile.highest {
        return Err(MeasureFailure::Count(SlowClockFailure::RateOutOfRange));
    }
    Ok(rate)
}
