//! One SAR/PWDET conversion, in the task of its caller, lent the registers.
use crate::fault::PhyFault;
use crate::record::{PhyRecord, Transaction, WaitSite};
use crate::wait::poll::{BoundedPoll, Holds};
use crate::wait::{PollSpan, Polled, WaitTally};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::Duration;

/// The longest a conversion was seen to take to its ready, after the trigger's settle.
///
/// MEASUREMENT: s31-a run 1792521908966-002e2465, 21,512 conversions,
/// 100 forced tracking ticks.
const READY_MEASURED: Duration = Duration::from_micros(20);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Readiness {
    /// The poll's time from the trigger's settle's end.
    pub elapsed: PollSpan,
    pub observations: u32,
    pub ready: crate::wait::Seen,
}

/// The tone SAR's ready poll: forty samples at most, the
/// first at once after the trigger's settle, a microsecond held between each two. It
/// holds 39 µs, a microsecond short of twice the longest measured. The bound ends samples
/// that are not ready alone, never a ready one that comes late.
pub(crate) const READY_POLL: BoundedPoll =
    BoundedPoll::constant::<40>(crate::wait::SETTLE_ONE_MICRO, Holds::Between);
const _: () = {
    if READY_POLL.longest().is_shorter_than(READY_MEASURED) {
        panic!("a tone conversion's poll holds for at least the longest measured");
    }
};

/// The longest one tone conversion spins: its two settles and every hold
/// of a poll that never sees ready; the reads are reads.
#[cfg(test)]
pub(crate) const TONE_CONVERSION_BOUND: Duration = crate::wait::bound::total([
    (1, crate::wait::SETTLE_ONE_MICRO.limit()),
    (1, crate::wait::SETTLE_TWO_MICROS.limit()),
    (1, READY_POLL.longest()),
]);

/// The longest one reference conversion of the power detector spins: its
/// two settles and its observation settle.
#[cfg(test)]
pub(crate) const REFERENCE_CONVERSION_BOUND: Duration = crate::wait::bound::total([
    (1, crate::wait::SETTLE_ONE_MICRO.limit()),
    (1, crate::wait::SETTLE_TWO_MICROS.limit()),
    (1, crate::wait::poll::OBSERVATION.limit()),
]);

/// Which poll reads a conversion's readiness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadyPoll {
    /// A tone conversion's: [`READY_POLL`],
    /// tallied as [`Polled::ToneSarReady`].
    Tone,
    /// The power detector's reference measurement: one observation
    /// settle of reads (one poll, 20 µs at most, back to back), tallied as
    /// [`Polled::PwdetReady`].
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
/// HW17_S31_SAR_HOLD_20261027 qualifies retained ready/result through 100
/// µs, so a read later than readiness loses nothing.
///
/// # Errors
///
/// [`PhyFault`]: the poll never saw ready; no result is read and
/// the record keeps `site`.
pub(crate) fn convert<K: SettleCounter + WaitTally + ?Sized, W: Watch>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    poll: ReadyPoll,
    arm: ToneArm,
    watch: &mut W,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u16, PhyFault> {
    use oer_soc_espressif_esp32s31_hal::radio::phy::power_detector;
    crate::hardware::arm_phy_power_detector_tone(registers);
    crate::wait::short_settle(counter, crate::wait::SETTLE_ONE_MICRO);
    power_detector::trigger_sar(registers);
    crate::wait::short_settle(counter, crate::wait::SETTLE_TWO_MICROS);
    // The poll begins here: the settle before it is its hold, not its
    // bound.
    let started = (K::COUNTS || W::WATCHES).then(|| counter.sample());
    let (kind, reads, ready) = match poll {
        ReadyPoll::Tone => {
            let Ok(sampled) = READY_POLL.run(counter, || {
                let ready = power_detector::sample_ready(registers).then_some(());
                Ok::<_, core::convert::Infallible>(ready)
            });
            (Polled::ToneSarReady, sampled.reads, sampled.seen())
        }
        ReadyPoll::Reference => {
            let mut reads = 0_u32;
            let ready = crate::wait::Seen::of(&crate::wait::poll::settled(counter, || {
                reads = reads.saturating_add(1);
                power_detector::sample_ready(registers).then_some(())
            }));
            (Polled::PwdetReady, reads, ready)
        }
    };
    if W::WATCHES
        && let Some(started) = started
    {
        watch.conversion(Readiness {
            elapsed: crate::wait::poll::told(counter, counter.sample().since(started)),
            observations: reads,
            ready,
        });
    }
    if K::COUNTS {
        crate::wait::poll::poll_ended(counter, kind, started, reads, ready);
    }
    if ready == crate::wait::Seen::NotReady {
        record.exhausted(site, Transaction::SarReady);
        return Err(PhyFault);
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
/// [`PhyFault`]: a conversion's poll never saw ready; the
/// conversions after it do not run and the record keeps `site`.
pub(crate) fn tone_sar<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    samples: core::num::NonZeroU8,
    poll: ReadyPoll,
    arm: ToneArm,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u16, PhyFault> {
    let mut sum = 0_u32;
    for _ in 0..samples.get() {
        let value = convert::<K, _>(counter, registers, poll, arm, &mut Unwatched, record, site)?;
        sum = sum.wrapping_add(u32::from(value));
    }
    // The average of `samples` values of 16 bits fits 16 bits.
    Ok(
        oer_portable_values_bounded::bits::U16::<16>::field_u32::<0>(
            sum / core::num::NonZeroU32::from(samples),
        )
        .get(),
    )
}
