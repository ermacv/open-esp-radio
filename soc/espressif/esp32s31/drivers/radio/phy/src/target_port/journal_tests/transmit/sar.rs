//! The SAR's conversion and the tone's average over the models, each
//! against the vendor's order written out on a journal of its own.

use super::*;
use crate::tx::sar::{ToneArm, Unwatched, convert, tone_sar};
use oer_ip_espressif_fe_block::power_detector::SarCode;

/// The conversion with `arm` over a SAR ready as `ready` says,
/// against the vendor's: its result and its record.
fn converted(
    ready: Readiness,
    arm: ToneArm,
    site: WaitSite,
) -> (Result<SarCode, PhyFault>, PhyRecord) {
    same(
        || devices(ready, IDLE),
        |counter, hardware, record| {
            convert::<_, _>(counter, hardware, arm, &mut Unwatched, record, site)
        },
        |counter, hardware| {
            let _sample = vendor_conversion(counter, hardware, arm);
        },
    )
}

/// A conversion never ready: its fault, the record's one exhaustion at
/// `site`.
fn never_ready(site: WaitSite) -> (Result<SarCode, PhyFault>, PhyRecord) {
    let mut record = PhyRecord::CLEAN;
    record.exhausted(site, Transaction::SarReady);
    (Err(PhyFault), record)
}

/// `phy_pwdet_tone_start`: the arm, 1 µs, the trigger, 2 µs, then up to
/// forty reads of the ready status with 1 µs between; ready, the arm
/// cleared as asked and the result read. Ready at the fortieth read is in
/// time; never, a fault at the site with no result read.
#[test]
fn a_conversion_arms_triggers_polls_forty_reads_and_reads_its_result() {
    for (ready, in_time) in [
        (Readiness::AtFirstRead, true),
        (
            Readiness::After(oer_portable_time_values::Duration::from_micros(9)),
            true,
        ),
        (
            Readiness::After(oer_portable_time_values::Duration::from_micros(81)),
            true,
        ),
        (
            Readiness::After(oer_portable_time_values::Duration::from_micros(82)),
            false,
        ),
        (Readiness::Never, false),
    ] {
        for (arm, site) in [ToneArm::Kept, ToneArm::Cleared]
            .into_iter()
            .zip([WaitSite::TxCap, WaitSite::TxPowerDetector])
        {
            let ran = converted(ready, arm, site);
            let expected = if in_time {
                (Ok(SarCode::new(0x0f0)), PhyRecord::CLEAN)
            } else {
                never_ready(site)
            };
            assert_eq!(ran, expected, "{ready:?} {arm:?}");
        }
    }
}

/// A watcher is told a conversion's poll from the trigger's settle's end:
/// on a clock a microsecond a read, ready at the first read is one
/// microsecond, whatever came before it.
#[test]
fn a_watcher_is_told_the_poll_from_the_trigger_s_settle() {
    struct Seen(std::vec::Vec<crate::tx::sar::Readiness>);
    impl crate::tx::sar::Watch for Seen {
        const WATCHES: bool = true;
        fn conversion(&mut self, readiness: crate::tx::sar::Readiness) {
            self.0.push(readiness);
        }
    }
    let mut seen = Seen(std::vec::Vec::new());
    let mut log = JournalLog::new(devices(Readiness::AtFirstRead, IDLE));
    let (result, _) = journalled(&mut log, |counter, hardware, record| {
        convert::<_, _>(
            counter,
            hardware,
            ToneArm::Kept,
            &mut seen,
            record,
            WaitSite::TxCap,
        )
    });
    assert_eq!(result, Ok(SarCode::new(0x0f0)));
    assert_eq!(
        seen.0,
        std::vec![crate::tx::sar::Readiness {
            elapsed: crate::wait::PollSpan::from_micros(1),
            observations: 1,
            ready: crate::wait::Seen::Ready,
        }]
    );
}

/// `phy_get_tone_sar_dout_`: the sum of its conversions over their count,
/// rounded down; a conversion that never reads ready ends the average with
/// no conversion after it.
#[test]
fn the_tone_s_average_is_its_conversions_sum_over_their_count_rounded_down() {
    const SAMPLES: Samples = Samples::Listed(&[0x101, 0x102, 0x104, 0x108]);
    let average = |ready, count| {
        same(
            || sampled(ready, SAMPLES, IDLE),
            |counter, hardware, record| {
                tone_sar::<_>(
                    counter,
                    hardware,
                    core::num::NonZeroU8::new(count).expect("a count"),
                    ToneArm::Kept,
                    record,
                    WaitSite::TxPower,
                )
            },
            |counter, hardware| {
                let _average = vendor_average(
                    counter,
                    hardware,
                    u32::from(count),
                    crate::tx::sar::ToneArm::Kept,
                );
            },
        )
    };
    for (count, expected) in [(1, 0x101), (2, 0x101), (3, 0x102), (4, 0x103)] {
        assert_eq!(
            average(Readiness::AtFirstRead, count),
            (Ok(SarCode::new(expected)), PhyRecord::CLEAN),
            "{count}"
        );
    }
    assert_eq!(average(Readiness::Never, 4), never_ready(WaitSite::TxPower));
}
