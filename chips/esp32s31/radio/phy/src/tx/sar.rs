//! One SAR/PWDET conversion, in the task of its caller, lent the registers.
use crate::executor::wait::{PhyShortDelay, Polled, WaitTally};
use crate::fault::PhyFault;
use crate::record::{PhyRecord, Transaction, WaitSite};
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Readiness {
    pub elapsed_micros: u64,
    pub observations: u16,
    pub ready: bool,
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
    crate::executor::wait::timed(
        counter,
        crate::executor::wait::Op::Sar,
        || -> Result<u16, PhyFault> {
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
            crate::executor::wait::poll::poll_ended(
                counter,
                kind,
                started,
                u32::from(reads),
                ready,
            );
            if !ready {
                record.exhausted(site, Transaction::SarReady);
                return Err(PhyFault::SarReady);
            }
            if arm == ToneArm::Cleared {
                crate::hardware::clear_phy_power_detector_tone_arm(registers);
            }
            Ok(power_detector::sample_sar(registers))
        },
    )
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
