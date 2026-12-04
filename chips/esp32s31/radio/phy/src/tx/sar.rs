//! One SAR/PWDET conversion, in the task of its caller, lent the registers.
#[cfg(test)]
use crate::executor::wait::{Kind, delay};
use crate::executor::wait::{PhyShortDelay, Polled, WaitTally};
use crate::fault::PhyFault;
use crate::record::{PhyRecord, Transaction, WaitSite};
#[cfg(test)]
use oer_portable_clock::Timer;
use oer_portable_settle::SettleCounter;
use oer_portable_time::Duration;

// MEASUREMENT: s31-a run 1792521908966-002e2465, 21,512 conversions,
// 100 forced tracking ticks, post-2-us-settle ready observations <= 20 us.
// Twice that maximum bounds only not-ready samples, never late ready samples.
pub(crate) const READY_LIMIT: Duration = Duration::from_micros(40);
const SAMPLE_INTERVAL_MICROS: u64 = 1;
#[cfg(test)]
const ARM_SETTLE_MICROS: u64 = 1;
const TRIGGER_SETTLE_MICROS: u64 = 2;
/// The two settles and the readiness bound.
#[cfg(test)]
const BOUND: Duration =
    Duration::from_micros(ARM_SETTLE_MICROS + TRIGGER_SETTLE_MICROS + READY_LIMIT.as_micros());

#[cfg(test)]
pub(crate) trait Io {
    fn arm_tone(&mut self);
    fn trigger(&mut self);
    fn ready(&mut self) -> bool;
    fn clear_tone(&mut self);
    fn sample(&mut self) -> u16;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Readiness {
    pub elapsed_micros: u64,
    pub observations: u16,
    pub ready: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct Sample {
    pub value: u16,
    pub readiness: Readiness,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum Error {
    NotReady(Readiness),
    DeadlineOverflow,
}
/// One conversion, lent the registers it reads and the timer of its task:
/// the tone armed, a named settle of at least 1 µs, the SAR triggered, a
/// named settle of at least 2 µs, then readiness read and, while it is not
/// ready and the bound of [`READY_LIMIT`] from the second settle's end is
/// not past, a wait of 1 µs on the timer before the next read. Each read is
/// made before the bound is compared, so a late wake that finds the
/// conversion finished succeeds; an unready end reads no result.
///
/// SOURCE: rev0 ROM `phy_pwdet_tone_start`: tone arm, minimum 1 µs, SAR
/// trigger, minimum 2 µs, ready observation, optional clear, result read.
/// HW17 (`research/hw-sar-hold.md`) qualifies retained ready/result
/// through 100 µs, so a read later than readiness loses nothing.
///
/// # Errors
///
/// [`Error::NotReady`] at the bound, with what was observed;
/// [`Error::DeadlineOverflow`] before any edge when the bound is past the
/// timer's range.
#[cfg(test)]
pub(crate) async fn convert_timed<
    D: PhyShortDelay,
    T: Timer + SettleCounter + WaitTally + ?Sized,
>(
    io: &mut impl Io,
    timer: &T,
    clear_tone: bool,
) -> Result<Sample, Error> {
    // The whole bound is checked before the first edge.
    if timer.now().checked_add(BOUND).is_none() {
        return Err(Error::DeadlineOverflow);
    }
    io.arm_tone();
    settle::<D, T>(timer, ARM_SETTLE_MICROS).await?;
    io.trigger();
    settle::<D, T>(timer, TRIGGER_SETTLE_MICROS).await?;
    let started = timer.now();
    let deadline = started
        .checked_add(READY_LIMIT)
        .ok_or(Error::DeadlineOverflow)?;
    let mut observations = 0_u16;
    loop {
        // `now` precedes this read: a wake after it must not expire a
        // conversion the read had not yet seen finish.
        let now = timer.now();
        let ready = io.ready();
        observations = observations.saturating_add(1);
        let readiness = Readiness {
            elapsed_micros: timer.now().saturating_duration_since(started).as_micros(),
            observations,
            ready,
        };
        if ready {
            if clear_tone {
                io.clear_tone();
            }
            let value = io.sample();
            return Ok(Sample { value, readiness });
        }
        if now >= deadline {
            return Err(Error::NotReady(readiness));
        }
        delay::<D, T>(timer, Kind::Completion, SAMPLE_INTERVAL_MICROS)
            .await
            .map_err(|_| Error::DeadlineOverflow)?;
    }
}

/// A named settle of `micros`, which `D` completes synchronously.
#[cfg(test)]
async fn settle<D: PhyShortDelay, T: Timer + SettleCounter + WaitTally + ?Sized>(
    timer: &T,
    micros: u64,
) -> Result<(), Error> {
    delay::<D, T>(timer, Kind::Settle, micros)
        .await
        .map_err(|_| Error::DeadlineOverflow)
}

/// The tone SAR's ready poll: [`READY_SAMPLES`] samples at most, the
/// first at once after the trigger's settle, a hold of
/// [`SAMPLE_INTERVAL_MICROS`] after each that is not ready and none after
/// the last. `READY_LIMIT`'s measurement is its source: the count holds
/// for at least that time.
pub(crate) const READY_SAMPLES: u16 = 40;
const _: () = {
    if (READY_SAMPLES as u64) * SAMPLE_INTERVAL_MICROS < READY_LIMIT.as_micros() {
        panic!("a tone conversion's poll holds for at least its measured bound");
    }
};
const READY_HOLD: oer_portable_settle::SettleLimit = crate::executor::wait::SETTLE_ONE_MICRO;

/// The longest one tone conversion spins: its two settles and every hold
/// of a poll that never sees ready; the reads are reads.
#[cfg(test)]
pub(crate) const TONE_CONVERSION_BOUND: Duration = Duration::from_micros(
    ARM_SETTLE_MICROS + TRIGGER_SETTLE_MICROS + (READY_SAMPLES as u64 - 1) * SAMPLE_INTERVAL_MICROS,
);

/// The longest one reference conversion of the power detector spins: its
/// two settles and its observation settle.
#[cfg(test)]
pub(crate) const REFERENCE_CONVERSION_BOUND: Duration = Duration::from_micros(
    ARM_SETTLE_MICROS + TRIGGER_SETTLE_MICROS + crate::executor::wait::poll::OBSERVATION_MICROS,
);

/// Which poll reads a conversion's readiness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadyPoll {
    /// A tone conversion's: [`READY_SAMPLES`] samples with their holds,
    /// tallied as [`Polled::ToneSarReady`].
    Tone,
    /// The power detector's reference measurement: one observation
    /// settle of reads, tallied as [`Polled::PwdetReady`].
    Reference,
}

/// What the tone's arm is once a conversion is ready.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToneArm {
    /// Left armed.
    Kept,
    /// Cleared before the result is read.
    Cleared,
}

/// A watcher of conversions: told each conversion's readiness poll.
pub(crate) trait Watch {
    /// Whether it watches: one that does not costs no clock read.
    const WATCHES: bool;
    fn conversion(&mut self, readiness: Readiness);
}

/// A watcher that watches nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Unwatched;

impl Watch for Unwatched {
    const WATCHES: bool = false;
    fn conversion(&mut self, _readiness: Readiness) {}
}

/// One conversion, whole: the tone armed, 1 µs, the SAR triggered, 2 µs,
/// then `poll` until ready; when ready the arm as `arm` says and the
/// result read. `watch` is told the poll: its time from the second
/// settle's end, its reads, and whether it saw ready.
///
/// SOURCE: rev0 ROM `phy_pwdet_tone_start`: tone arm, minimum 1 µs, SAR
/// trigger, minimum 2 µs, ready observation, optional clear, result read.
/// HW17 (`research/hw-sar-hold.md`) qualifies retained ready/result
/// through 100 µs, so a read later than readiness loses nothing.
///
/// # Errors
///
/// [`PhyFault::SarReady`]: the poll never saw ready; no result is read and
/// the record keeps `site`.
pub(crate) fn convert<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, W: Watch>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    poll: ReadyPoll,
    arm: ToneArm,
    watch: &mut W,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u16, PhyFault> {
    use oer_chips_esp32s31_hal::radio::phy::power_detector;
    const {
        if (D::MAX_MICROS as u64) < TRIGGER_SETTLE_MICROS {
            panic!("the backend completes a conversion's settles");
        }
    }
    crate::hardware::arm_phy_power_detector_tone(registers);
    D::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
    power_detector::trigger_sar(registers);
    D::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
    let started = if K::COUNTS || W::WATCHES {
        counter.sample()
    } else {
        0
    };
    let (kind, reads, ready) = match poll {
        ReadyPoll::Tone => {
            let mut reads = 0_u16;
            let mut ready = false;
            for sample in 1..=READY_SAMPLES {
                reads = sample;
                if power_detector::sample_ready(registers) {
                    ready = true;
                    break;
                }
                if sample < READY_SAMPLES {
                    D::settle(counter, READY_HOLD);
                }
            }
            (Polled::ToneSarReady, reads, ready)
        }
        ReadyPoll::Reference => {
            let mut reads = 0_u16;
            let ready = crate::executor::wait::poll::settled(counter, || {
                reads = reads.saturating_add(1);
                power_detector::sample_ready(registers).then_some(())
            })
            .is_ok();
            (Polled::PwdetReady, reads, ready)
        }
    };
    if W::WATCHES {
        watch.conversion(Readiness {
            elapsed_micros: crate::executor::wait::poll::micros_of(
                counter,
                counter.sample().wrapping_sub(started),
            ),
            observations: reads,
            ready,
        });
    }
    crate::executor::wait::poll::poll_ended(counter, kind, started, u32::from(reads), ready);
    if !ready {
        record.exhausted(site, Transaction::SarReady);
        return Err(PhyFault::SarReady);
    }
    if arm == ToneArm::Cleared {
        crate::hardware::clear_phy_power_detector_tone_arm(registers);
    }
    Ok(power_detector::sample_sar(registers))
}

/// `samples` conversions ([`convert`] by `poll`) and their average,
/// rounded down: rev0 ROM `phy_get_tone_sar_dout_`'s sum over its count.
///
/// # Errors
///
/// [`PhyFault::SarReady`]: a conversion's poll never saw ready; the
/// conversions after it do not run and the record keeps `site`.
pub(crate) fn tone_sar<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    samples: core::num::NonZeroU8,
    poll: ReadyPoll,
    arm: ToneArm,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u16, PhyFault> {
    let mut sum = 0_u32;
    for _ in 0..samples.get() {
        let value =
            convert::<D, K, _>(counter, registers, poll, arm, &mut Unwatched, record, site)?;
        sum = sum.wrapping_add(u32::from(value));
    }
    // The average of `samples` values of 16 bits fits 16 bits.
    Ok((sum / core::num::NonZeroU32::from(samples)) as u16)
}

#[cfg(test)]
impl Io for oer_chips_esp32s31_hal::radio::domain::PhyHardware<'_> {
    fn arm_tone(&mut self) {
        crate::hardware::arm_phy_power_detector_tone(self);
    }
    fn trigger(&mut self) {
        oer_chips_esp32s31_hal::radio::phy::power_detector::trigger_sar(self);
    }
    fn ready(&mut self) -> bool {
        oer_chips_esp32s31_hal::radio::phy::power_detector::sample_ready(self)
    }
    fn clear_tone(&mut self) {
        crate::hardware::clear_phy_power_detector_tone_arm(self);
    }
    fn sample(&mut self) -> u16 {
        oer_chips_esp32s31_hal::radio::phy::power_detector::sample_sar(self)
    }
}
#[cfg(test)]
mod tests;
