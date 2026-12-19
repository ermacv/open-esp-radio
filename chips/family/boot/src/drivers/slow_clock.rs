//! The slow clock's measurement against the crystal: a timer group counts
//! the crystal's cycles over a number of the slow clock's cycles.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:100-149`
//! (`rtc_clk_cal_internal`): a running periodic calculation is ended first,
//! then the clock is selected, a one-shot count started and polled until it
//! is ready or the counter's own timeout ends it, and the counter is
//! stopped whatever the end.
use crate::{
    Access, BootFailure, SlowClockFailure,
    slow_clock::{Hertz, SlowClockRate},
    wait::{BootDeadline, BootWait},
};
use oer_portable_clock::Clock;

/// One sample of the counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Count {
    /// The count is ready with the crystal cycles it counted.
    Ready(u32),
    /// The counter's own timeout ended the count.
    TimedOut,
    /// The count runs.
    Running,
}

/// How the counter calculates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// A periodic calculation runs.
    Periodic,
    /// One-shot calculations, none of which runs unasked.
    OneShot,
}

/// The counter's sourced operations, each one store series or one sample.
pub trait Registers {
    /// The slow clock's cycles one count runs over.
    const SLOW_CYCLES: u32;
    /// How the counter calculates.
    fn mode(&self, access: Access<'_>) -> Mode;
    /// Lower the counter's timeout to one crystal cycle, which ends a
    /// running periodic calculation at once.
    fn end_periodic(&mut self, access: Access<'_>);
    /// Select the slow clock as the counter's target, undivided.
    fn select(&mut self, access: Access<'_>);
    /// Start one count over [`Self::SLOW_CYCLES`], its timeout after the
    /// crystal cycles the chip's threshold names.
    fn start(&mut self, access: Access<'_>);
    /// Sample the counter.
    fn count(&self, access: Access<'_>) -> Count;
    /// Stop the counter, leaving the slow clock selected undivided.
    fn stop(&mut self, access: Access<'_>);
}

/// The crystal the counter counts and the measurement's two waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub crystal: Hertz,
    /// The end of a periodic calculation that runs at the start.
    pub end_periodic: BootWait,
    /// The count, bounded past the counter's own timeout.
    pub count: BootWait,
}

/// Measure the slow clock: end a periodic calculation that runs, select
/// the slow clock, count, and stop the counter whether the count ended or
/// not. Refused with the wait that passed its bound or the deadline, with
/// the counter's own timeout, or with an empty count.
pub fn measure<R: Registers, C: Clock + ?Sized>(
    registers: &mut R,
    profile: &Profile,
    deadline: &BootDeadline<'_, C>,
) -> Result<SlowClockRate, BootFailure> {
    if registers.mode(Access::new()) == Mode::Periodic {
        registers.end_periodic(Access::new());
        deadline.poll(profile.end_periodic, || {
            match registers.count(Access::new()) {
                Count::Running => None,
                Count::Ready(_) | Count::TimedOut => Some(()),
            }
        })?;
    }
    registers.select(Access::new());
    registers.start(Access::new());
    let counted = deadline.poll(profile.count, || match registers.count(Access::new()) {
        Count::Ready(cycles) => Some(Ok(cycles)),
        Count::TimedOut => Some(Err(SlowClockFailure::Timeout)),
        Count::Running => None,
    });
    registers.stop(Access::new());
    let crystal_cycles = counted??;
    Ok(SlowClockRate::counted(
        profile.crystal,
        R::SLOW_CYCLES,
        crystal_cycles,
    )?)
}
