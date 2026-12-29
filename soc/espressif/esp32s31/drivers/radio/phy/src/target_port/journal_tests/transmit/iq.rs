//! The TX IQ's procedures over the models, each against the vendor's
//! order written out on a journal of its own; the outcomes and the
//! records against the vendor's arithmetic.
//!
//! The calibration reads the first tone path's control word before its
//! environment's set-up, where the vendor reads it after (the debt at the
//! procedure's `ToneWord`): its runs are compared without the word's
//! reads ([`without_tone_word_reads`]), every write of the word kept, and
//! each run first leaves the word holding a tone, so that the write back
//! shows what the read found.

use super::*;
use crate::analog::dcode::DcodePair;
use crate::analog::rfpll::journal_tests::{AT_ONCE, CountedSpace, Synthesizer};
use crate::calibration::iq::IqCorrection;
use crate::tx::iq::{
    PhyTxIqCalibrationOutcome, PhyTxIqCalibrationRequest, PhyTxIqCalibrationVariant,
    PhyTxIqCoverRequest, PhyTxIqInitOutcome, PhyTxIqInitParameters, PhyTxIqMisPowerRequest,
    tx_iq_calibration, tx_iq_cover, tx_iq_init, tx_iq_linear_power, tx_iq_loopback,
    tx_iq_mis_power,
};
use crate::tx::sar::ReadyPoll;
use PbusPath::{First, Second};
use PhyTxIqCalibrationVariant::{Initial, Loopback};
use Selector::{Bb, Rfrx, RftxA, RftxB};
use oer_ip_espressif_fe_block::pbus::PhyClockPair;
use oer_ip_espressif_fe_block::tones::TxIqMismatchPolarity;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::without_tone_word_reads;
use std::vec::Vec;

/// The SAR sample whose linear power's pass, against [`REFERENCE_CODES`]
/// (a reference of 0x140), is `signal << 10 / 0x140`: the signal 39 below
/// it.
const fn sample_of_signal(signal: u16) -> u16 {
    signal + 39
}

/// A SAR sample whose power, with [`REFERENCE_CODES`] and the offset
/// 360, is `power`: the vendor's `phy_tx_power_db` read back.
fn at_power(power: i16) -> u16 {
    (0..0x1000)
        .find(|&sample| {
            crate::tx::calibration::phy_tx_power_db(
                crate::tx::sar::SarCode::new(sample),
                crate::ReferenceCodes::halfwords(REFERENCE_CODES),
            )
            .quarters()
            .get()
                == power
        })
        .expect("a sample of that power")
}

/// The samples `sample` gives each of the first `count` reads, the last
/// past them.
fn listed(count: u32, sample: impl Fn(u32) -> u16) -> Samples {
    Samples::Listed((0..count).map(sample).collect::<Vec<_>>().leak())
}

/// The models, each conversion ready at its first read, its samples as
/// `samples` says.
fn models(samples: Samples) -> Devices {
    sampled(Conversion::After(0), samples, IDLE)
}

/// A cover's sixteen conversions an iteration: the inverted polarity's
/// pair 256, 288 (a gain correction of 8), then the normal's 288, 256 (a
/// phase correction of 15).
fn moving(conversion: u32) -> u16 {
    sample_of_signal(match conversion % 16 {
        0..=3 | 12..=15 => 40,
        _ => 45,
    })
}

/// The coefficients a cover over [`moving`] writes: each iteration's,
/// then the last.
const MOVED: [(i8, i8); 8] = [
    (0, 0),
    (-8, -15),
    (-16, -30),
    (-24, -45),
    (-24, -45),
    (-24, -45),
    (-24, -45),
    // -24 less (4 × 8 + 2) >> 2 = 8 is -32, bounded to -31; -45 less
    // (4 × 15 + 2) >> 2 = 15 is -60.
    (-31, -60),
];

/// The coefficients a cover over equal powers writes.
const STILL: [(i8, i8); 8] = [(0, 0); 8];

/// The vendor's linear power (`phy_txtone_linear_pwr`): two averages of
/// two tone conversions. Whether it ended.
///
/// SOURCE: libphy `phy_txtone_linear_pwr`.
fn vendor_linear_power<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    cleared: crate::tx::sar::ToneArm,
) -> bool {
    (0..2).all(|_| vendor_average(counter, hardware, 2, ReadyPoll::Tone, cleared).is_some())
}

/// The vendor's mismatch power (`phy_txiq_get_mis_pwr`): the polarity's
/// first image at `attenuation` with `selector`, 2 µs, a linear power;
/// its second image, 2 µs, a linear power. Whether it ended.
///
/// SOURCE: libphy `phy_txiq_get_mis_pwr`.
fn vendor_mis_power<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    polarity: TxIqMismatchPolarity,
    attenuation: u8,
    selector: u16,
    cleared: crate::tx::sar::ToneArm,
) -> bool {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .configure_txiq_mismatch_power_first(
            polarity,
            crate::journal_runs::attenuation(attenuation),
            crate::journal_runs::selector(u32::from(selector)),
        );
    settle(counter, Duration::from_micros(2));
    if !vendor_linear_power(counter, hardware, cleared) {
        return false;
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .configure_txiq_mismatch_power_second(polarity);
    settle(counter, Duration::from_micros(2));
    vendor_linear_power(counter, hardware, cleared)
}

/// The vendor's cover (`phy_txiq_cover`): seven iterations, each its
/// coefficients of `written` (the gain, then the phase), the inverted
/// polarity's mismatch power at `attenuations[0]` and the normal's at
/// `attenuations[1]`; then the last coefficients of `written`. Whether it
/// ended.
///
/// SOURCE: libphy `phy_txiq_cover`.
fn vendor_cover<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    [inverted, normal]: [u8; 2],
    cleared: crate::tx::sar::ToneArm,
    written: [(i8, i8); 8],
) -> bool {
    let [iterations @ .., (gain, phase)] = written;
    for (gain, phase) in iterations {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .set_tx_iq_gain_coefficient(gain);
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .set_tx_iq_phase_coefficient(phase);
        if !vendor_mis_power(
            counter,
            hardware,
            TxIqMismatchPolarity::Inverted,
            inverted,
            0x80,
            cleared,
        ) || !vendor_mis_power(
            counter,
            hardware,
            TxIqMismatchPolarity::Normal,
            normal,
            0x80,
            cleared,
        ) {
            return false;
        }
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .set_tx_iq_gain_coefficient(gain);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .set_tx_iq_phase_coefficient(phase);
    true
}

/// The vendor's loopback (`phy_loopback_mode_en`): its enable field as
/// `state` says, its bus waits 20 µs each, ours; then the TX and the RX
/// clock pairs in `state`. Whether the field's write ended.
///
/// SOURCE: libphy `phy_loopback_mode_en`.
pub(in crate::target_port::journal_tests) fn vendor_loopback<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    state: PhyClockPair,
) -> bool {
    use crate::analog::i2c::analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE;
    let enable = analog_bus::routed_field(TX_IQ_LOOPBACK_ENABLE).expect("a host serves the block");
    let enable = match state {
        PhyClockPair::Enabled => enable.place(1),
        PhyClockPair::Disabled => enable.place(0),
    }
    .expect("one bit");
    let ended = vendor_field(counter, hardware, enable);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_tx_clock_pair(state);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_rx_clock_pair(state);
    ended
}

/// The loopback's seven gain force tests, with [`ENVIRONMENT`]'s RX path.
///
/// SOURCE: libphy `phy_set_loopback_gain`.
const LOOPBACK_GAIN: [(Selector, PbusPath, u16); 7] = [
    (RftxA, Second, 1),
    (RftxA, First, 0x83),
    (RftxB, First, 0x1df),
    (Rfrx, First, 0),
    // `phy_param[2]`.
    (Rfrx, Second, 0xbf),
    (Bb, First, 0x1f9),
    (Bb, Second, 0),
];

/// What a calibration's measurement does: the attenuation's search at its
/// `tones`, then the cover at `cover` (the inverted polarity's, then the
/// normal's) writing `written`.
#[derive(Clone, Copy)]
struct Measured {
    tones: &'static [u8],
    cover: [u8; 2],
    written: [(i8, i8); 8],
}

/// The vendor's calibration (`phy_rfcal_txiq`) in `variant`'s form: the
/// correction mode; in the Initial form the TX calibration's entry and its
/// four DCO points forced again (`phy_pbus_set_dco`), in the
/// Loopback form PBUS's debug mode, the loopback enabled and its seven
/// gain force tests; the tone word read; the attenuation's search, each
/// tone at the selector 0x80 and two conversions with the arm kept; the
/// cover; then the exit, the tone word written back, in the Loopback form
/// the loopback disabled, and the correction mode left. A step that does
/// not end ends the set-up or the measurement; the take-down runs whole.
/// Whether it ended.
///
/// SOURCE: libphy `phy_rfcal_txiq`.
fn vendor_calibration<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    variant: PhyTxIqCalibrationVariant,
    measured: Measured,
) -> bool {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .begin_tx_iq_correction();
    let set_up = match variant {
        // `phy_pbus_set_dco` after the entry: its last four force tests,
        // the DCO points, again.
        Initial => {
            vendor_entry(counter, hardware, ENVIRONMENT)
                && super::debug_forces(ENVIRONMENT)[11..]
                    .iter()
                    .all(|&(selector, path, value)| {
                        vendor_force(counter, hardware, selector, path, value).is_ok()
                    })
        }
        Loopback => {
            crate::analog::pbus::debug_mode(hardware);
            vendor_loopback(counter, hardware, PhyClockPair::Enabled)
                && LOOPBACK_GAIN.iter().all(|&(selector, path, value)| {
                    vendor_force(counter, hardware, selector, path, value).is_ok()
                })
        }
    };
    let word = oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .read_tone_control();
    let ended = set_up
        && measured.tones.iter().all(|&step| {
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                .configure_power_control_tone(
                    crate::journal_runs::selector(0x80),
                    crate::journal_runs::attenuation(step),
                );
            // `phy_get_power_atten`: the tone step, then 2 µs.
            settle(counter, Duration::from_micros(2));
            vendor_average(
                counter,
                hardware,
                2,
                ReadyPoll::Tone,
                crate::tx::sar::ToneArm::Kept,
            )
            .is_some()
        })
        && vendor_cover(
            counter,
            hardware,
            measured.cover,
            crate::tx::sar::ToneArm::Kept,
            measured.written,
        );
    vendor_exit(counter, hardware);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .write_back_tone_control(word);
    if variant == Loopback {
        let _ended = vendor_loopback(counter, hardware, PhyClockPair::Disabled);
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware).end_tx_iq_correction();
    ended
}

/// A tone left in the first tone path's control word before a run: the
/// word the calibration reads is not zero.
fn toned<A: Answers>(hardware: &mut Journalled<'_, '_, A>) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .configure_power_control_tone(
            crate::journal_runs::selector(0x81),
            crate::journal_runs::attenuation(0x2c),
        );
}

fn calibration(variant: PhyTxIqCalibrationVariant) -> PhyTxIqCalibrationRequest {
    PhyTxIqCalibrationRequest {
        variant,
        environment: ENVIRONMENT,
        attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(0x40),
        selector: crate::hardware::ToneSelector::Calibration,
        reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
    }
}

/// The calibration in `variant`'s form over `make`, after [`toned`],
/// against the vendor's measuring as `measured` says, compared without
/// the tone word's reads: its result and its record.
fn calibrated(
    make: impl Fn() -> Devices,
    variant: PhyTxIqCalibrationVariant,
    measured: Measured,
) -> (Result<PhyTxIqCalibrationOutcome, PhyFault>, PhyRecord) {
    runs::same_by(
        make,
        without_tone_word_reads,
        |counter, hardware, record| {
            toned(hardware);
            tx_iq_calibration::<_, _>(counter, hardware, calibration(variant), record)
        },
        |counter, hardware| {
            toned(hardware);
            let _ended = vendor_calibration(counter, hardware, variant, measured);
        },
    )
}

/// The search's samples, two at the power 0x40, then the cover's over
/// [`moving`].
fn found_at_once_then_moving() -> Samples {
    let target = at_power(0x40);
    listed(2 + 7 * 16, |conversion| match conversion {
        0 | 1 => target,
        _ => moving(conversion - 2),
    })
}

/// `phy_txtone_linear_pwr`: two passes of two conversions, each pass's
/// signal over the reference `<< 10`, summed in 16 bits; a zero reference
/// counts as one.
#[test]
fn the_linear_power_sums_two_passes_of_the_signal_over_the_reference() {
    for (codes, signal, power) in [
        // 40 << 10 / 0x140 = 128, two passes.
        (REFERENCE_CODES, 40, 256),
        // 45 << 10 / 0x140 = 144.
        (REFERENCE_CODES, 45, 288),
        // A zero reference is one: 61 << 10 = 62 464 keeps its low 16
        // bits, -3 072, and the two passes wrap to -6 144.
        ([0x40, 0x40], 61, -6144),
    ] {
        for cleared in [false, true] {
            let ran = same(
                || models(Samples::Constant(sample_of_signal(signal))),
                |counter, hardware, record| {
                    tx_iq_linear_power::<_>(
                        counter,
                        hardware,
                        crate::ReferenceCodes::halfwords(codes),
                        if cleared {
                            crate::tx::sar::ToneArm::Cleared
                        } else {
                            crate::tx::sar::ToneArm::Kept
                        },
                        record,
                        WaitSite::TxIq,
                    )
                },
                |counter, hardware| {
                    assert!(vendor_linear_power(
                        counter,
                        hardware,
                        if cleared {
                            crate::tx::sar::ToneArm::Cleared
                        } else {
                            crate::tx::sar::ToneArm::Kept
                        }
                    ));
                },
            );
            assert_eq!(
                ran,
                (
                    Ok(crate::tx::iq::MismatchRatio::new(power)),
                    PhyRecord::CLEAN
                ),
                "{codes:?} {signal}"
            );
        }
    }
}

/// `phy_txiq_get_mis_pwr`: each polarity's two images, each 2 µs before
/// its linear power.
#[test]
fn the_mismatch_power_measures_each_polarity_image_after_two_microseconds() {
    for polarity in [TxIqMismatchPolarity::Inverted, TxIqMismatchPolarity::Normal] {
        let (result, record) = same(
            || {
                models(listed(8, |conversion| {
                    sample_of_signal(if conversion < 4 { 40 } else { 45 })
                }))
            },
            |counter, hardware, record| {
                tx_iq_mis_power::<_>(
                    counter,
                    hardware,
                    PhyTxIqMisPowerRequest {
                        polarity,
                        attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(0x2c),
                        selector: crate::hardware::ToneSelector::Calibration,
                        reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
                    },
                    record,
                    WaitSite::TxIq,
                )
            },
            |counter, hardware| {
                assert!(vendor_mis_power(
                    counter,
                    hardware,
                    polarity,
                    0x2c,
                    0x80,
                    crate::tx::sar::ToneArm::Kept
                ));
            },
        );
        assert_eq!(
            result.map(|outcome| outcome.power),
            Ok([256, 288].map(crate::tx::iq::MismatchRatio::new)),
            "{polarity:?}"
        );
        assert_eq!(record, PhyRecord::CLEAN);
    }
}

/// The cover at `attenuation` over `samples` against the vendor's at the two
/// tones `cover`, writing `written`: its result and its record.
fn covered_at(
    attenuation: i8,
    cover: [u8; 2],
    samples: Samples,
    written: [(i8, i8); 8],
) -> (
    Result<crate::tx::iq::PhyTxIqCoverOutcome, PhyFault>,
    PhyRecord,
) {
    same(
        || models(samples),
        |counter, hardware, record| {
            tx_iq_cover::<_>(
                counter,
                hardware,
                PhyTxIqCoverRequest {
                    attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
                        attenuation,
                    ),
                    selector: crate::hardware::ToneSelector::Calibration,
                    reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
                },
                record,
                WaitSite::TxIq,
            )
        },
        |counter, hardware| {
            assert!(vendor_cover(
                counter,
                hardware,
                cover,
                crate::tx::sar::ToneArm::Kept,
                written
            ));
        },
    )
}

/// The cover at 0x30.
fn covered(
    samples: Samples,
    written: [(i8, i8); 8],
) -> (
    Result<crate::tx::iq::PhyTxIqCoverOutcome, PhyFault>,
    PhyRecord,
) {
    covered_at(0x30, [0x24, 0x30], samples, written)
}

/// The gain's tone lies 12 below the phase's and stops at zero, from below zero too: the vendor's
/// byte is signed. No calibration gives one below zero
/// ([`crate::tx::calibration::ToneAttenuation`]).
///
/// SOURCE(esp32s31): rev0 ROM `phy_txiq_cover` run at 80, 5, 255 and 236: the tones 68 and 80, 0
/// and 5, 0 and -1, 0 and -20.
#[test]
fn the_gain_s_tone_stops_at_zero() {
    for (attenuation, tones) in [
        (80, [68, 80]),
        (5, [0, 5]),
        (-1, [0, 0xff]),
        (-20, [0, 0xec]),
    ] {
        let (result, record) =
            covered_at(attenuation, tones, Samples::Constant(at_power(0x40)), STILL);
        assert!(result.is_ok(), "{attenuation}");
        assert_eq!(record, PhyRecord::CLEAN, "{attenuation}");
    }
}

/// `phy_txiq_cover`: seven iterations; each writes the gain, then the
/// phase, then measures the inverted polarity 12 below the attenuation
/// and the normal at it. The first three move the coefficients by their
/// corrections; the last four sum them, and their rounded quarter moves
/// the coefficients last, bounded to ±31 and ±63.
#[test]
fn the_cover_moves_three_times_then_by_the_rounded_average_of_four() {
    let (result, record) = covered(listed(7 * 16, moving), MOVED);
    let outcome = result.expect("the cover ends");
    assert_eq!(
        (outcome.correction, outcome.iterations),
        (IqCorrection::new(-31, -60), 7)
    );
    assert_eq!(record, PhyRecord::CLEAN);
}

/// `phy_txiq_cover`'s average: the last four gain corrections 2, 0, 0, 0
/// sum to 2, whose rounded quarter `(2 + 2) >> 2` is 1; the first three
/// move nothing.
#[test]
fn the_cover_rounds_its_average_at_the_half() {
    // Every image at the signal 40 (a power of 256) but the fourth
    // iteration's inverted second image, at 41 (262): a gain correction
    // of (6 * 0x800 / 256 + 0x10) >> 5 = 2.
    let samples = listed(7 * 16, |conversion| {
        sample_of_signal(if (52..56).contains(&conversion) {
            41
        } else {
            40
        })
    });
    let mut written = STILL;
    written[7] = (-1, 0);
    let (result, record) = covered(samples, written);
    let outcome = result.expect("the cover ends");
    assert_eq!(outcome.correction, IqCorrection::new(-1, 0));
    assert_eq!(record, PhyRecord::CLEAN);
}

/// `phy_loopback_mode_en`: the loopback's enable field, then the TX and
/// the RX clock pairs in the same state.
#[test]
fn the_loopback_writes_its_field_then_both_clock_pairs() {
    for state in [PhyClockPair::Enabled, PhyClockPair::Disabled] {
        let ran = same(
            || models(Samples::Constant(0)),
            |counter, hardware, record| {
                tx_iq_loopback(counter, hardware, state, record, WaitSite::TxIqField)
            },
            |counter, hardware| assert!(vendor_loopback(counter, hardware, state)),
        );
        assert_eq!(ran, (Ok(()), PhyRecord::CLEAN), "{state:?}");
    }
}

/// `phy_rfcal_txiq` in either form, its levels in the vendor's order both
/// ways; the outcome is the cover's coefficients, the gain's six bits over
/// the phase's seven, at the attenuation the search found.
#[test]
fn each_form_nests_its_levels_in_the_vendor_s_order() {
    for variant in [Initial, Loopback] {
        let (result, record) = calibrated(
            || models(found_at_once_then_moving()),
            variant,
            Measured {
                tones: &[0x40],
                cover: [0x34, 0x40],
                written: MOVED,
            },
        );
        assert_eq!(
            result,
            Ok(PhyTxIqCalibrationOutcome {
                correction: IqCorrection::new(-31, -60),
                attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(0x40),
            }),
            "{variant:?}"
        );
        assert_eq!(record, PhyRecord::CLEAN, "{variant:?}");
    }
}

/// The departure the comparison leaves out: the calibration's first
/// difference from the vendor's whole order is its read of the tone word,
/// in either form, and it reads the word as many times as the vendor: one
/// read moved, none added.
#[test]
fn the_calibration_departs_from_the_vendor_s_order_at_the_tone_word_s_read_alone() {
    for variant in [Initial, Loopback] {
        let measured = Measured {
            tones: &[0x40],
            cover: [0x34, 0x40],
            written: MOVED,
        };
        // The reads of the word in each run's journal.
        let reads = [core::cell::Cell::new(0), core::cell::Cell::new(0)];
        let count = |run: usize, log: &JournalLog<Devices>| {
            let entries = log.entries();
            reads[run].set(entries.len() - without_tone_word_reads(&entries).len());
        };
        let difference = oer_portable_machine_model::compare_runs(
            || models(found_at_once_then_moving()),
            |log| {
                let (result, _) = journalled(log, |counter, hardware, record| {
                    toned(hardware);
                    tx_iq_calibration::<_, _>(counter, hardware, calibration(variant), record)
                });
                assert!(result.is_ok(), "{variant:?}");
                count(0, log);
            },
            |log| {
                let ((), _) = journalled(log, |counter, hardware, _| {
                    toned(hardware);
                    assert!(vendor_calibration(counter, hardware, variant, measured));
                });
                count(1, log);
            },
        )
        .expect("the read departs");
        // Every read-modify-write of the tone's and the calibration's own:
        // as many in either run.
        assert_eq!(reads[0].get(), reads[1].get(), "{variant:?}");
        let read = difference.first.expect("the procedure's entry");
        assert!(
            without_tone_word_reads(&[read]).is_empty(),
            "{variant:?}: {difference:?}"
        );
    }
}

/// The search of `phy_rfcal_txiq` aims at the power 0x40: a power within
/// 3 of it stops the search at its start; 0x44, one past, moves it six
/// times, and the cover runs at the attenuation found, the inverted
/// polarity 12 below.
#[test]
fn the_calibration_aims_at_0x40_and_covers_at_the_attenuation_found() {
    const MOVES: &[u8] = &[0x40, 0x44, 0x48, 0x4c, 0x50, 0x54];
    for (power, tones, found) in [
        (0x3d, &[0x40][..], 0x40),
        (0x43, &[0x40][..], 0x40),
        (0x44, MOVES, 0x58),
    ] {
        let (result, record) = calibrated(
            || models(Samples::Constant(at_power(power))),
            Initial,
            Measured {
                tones,
                cover: [found - 12, found],
                written: STILL,
            },
        );
        assert_eq!(
            result.map(|outcome| (
                outcome.attenuation.quarters().cast_unsigned(),
                outcome.correction.word()
            )),
            Ok((found, 0)),
            "{power:#x}"
        );
        assert_eq!(record, PhyRecord::CLEAN, "{power:#x}");
    }
}

/// A fault ends the calibration where it happened and takes every level
/// down in the vendor's order: each force test stuck from each of the
/// run's, each analog command stuck from each of the run's, or a
/// conversion never ready.
#[test]
fn every_fault_of_the_calibration_takes_its_levels_down() {
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
        AnalogAsWritten, AnalogMaster, HostScript,
    };
    const STOPPED: Measured = Measured {
        tones: &[0x40],
        cover: [0x34, 0x40],
        written: STILL,
    };
    let on_target = || models(Samples::Constant(at_power(0x40)));
    // The entry's fifteen force tests and the four DCO points again, or
    // the loopback's seven, and the exit's seven; the loopback's two field
    // writes, two commands each.
    for (variant, forces, commands) in [(Initial, 15 + 4 + 7, 0), (Loopback, 7 + 7, 4)] {
        let mut log = JournalLog::new(on_target());
        let (result, _) = journalled(&mut log, |counter, hardware, record| {
            tx_iq_calibration::<_, _>(counter, hardware, calibration(variant), record)
        });
        assert!(result.is_ok(), "{variant:?}");
        assert_eq!(
            (
                log.answers().fe.pbus.commands(),
                log.answers().analog.commands()
            ),
            (forces, commands),
            "{variant:?}"
        );
        for stuck in 0..forces {
            let (result, record) = calibrated(
                || {
                    let mut devices = on_target();
                    devices.fe.pbus =
                        oer_ip_espressif_fe_model::pbus::Pbus::new(PbusScript::StuckFrom(stuck));
                    devices
                },
                variant,
                STOPPED,
            );
            assert_eq!(result.map(|_| ()), Err(PhyFault), "{variant:?} {stuck}");
            // The exit runs last, every force test of it stuck.
            assert_eq!(
                record.last_cause(),
                Some((WaitSite::TxIqEnvironment, crate::record::Cause::Pbus)),
                "{variant:?} {stuck}"
            );
        }
        for stuck in 0..commands {
            let (result, record) = calibrated(
                || {
                    let mut devices = on_target();
                    devices.analog = AnalogMaster::new(
                        HostScript::StuckFrom(stuck),
                        AnalogAsWritten::behind_the_sensor_s_power_on(),
                    );
                    devices
                },
                variant,
                STOPPED,
            );
            assert_eq!(result.map(|_| ()), Err(PhyFault), "{variant:?} {stuck}");
            assert_eq!(
                record.last_cause(),
                Some((WaitSite::TxIqField, crate::record::Cause::AnalogBus)),
                "{variant:?} {stuck}"
            );
        }
        let (result, record) = calibrated(
            || sampled(Conversion::Never, Samples::Constant(0), IDLE),
            variant,
            STOPPED,
        );
        assert_eq!(result.map(|_| ()), Err(PhyFault), "{variant:?}");
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxIq, crate::record::Cause::SarReady)),
            "{variant:?}"
        );
    }
}

/// The loopback's gain force test that does not answer keeps the TX IQ's
/// site in the record: PBUS busy for the run's first 40 µs runs the first
/// of them out and answers the exit's; the calibration ends with the PBUS
/// fault, every level down in the vendor's order.
#[test]
fn the_loopback_s_gain_force_fault_keeps_the_tx_iq_s_site() {
    let (result, record) = calibrated(
        || {
            let mut devices = models(Samples::Constant(at_power(0x40)));
            devices.fe.pbus = oer_ip_espressif_fe_model::pbus::Pbus::new(PbusScript::Idle(
                HostIdle::After(oer_portable_time_values::Duration::from_micros(40)),
            ));
            devices
        },
        Loopback,
        Measured {
            tones: &[],
            cover: [0, 0],
            written: STILL,
        },
    );
    assert_eq!(result.map(|_| ()), Err(PhyFault));
    assert_eq!(
        (record.count(), record.last()),
        (
            1,
            Some(crate::record::ExhaustedWait {
                site: WaitSite::TxIq,
                transaction: Transaction::Pbus(oer_ip_espressif_fe_block::pbus::ForceTest::new(
                    oer_ip_espressif_fe_block::pbus::PbusPoint::new(RftxA, Second),
                    1,
                )),
            })
        )
    );
}

/// The Loopback form's take-down when both its exit and the loopback's
/// disabling fail: the exit's fault answers, the loopback's last in the
/// record.
#[test]
fn the_exit_s_fault_answers_before_the_loopback_s() {
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
        AnalogAsWritten, AnalogMaster, HostScript,
    };
    let (result, record) = calibrated(
        || {
            let mut devices = models(found_at_once_then_moving());
            // The exit's force tests, after the gain's seven; the
            // disabling's two commands, after the enabling's two.
            devices.fe.pbus = oer_ip_espressif_fe_model::pbus::Pbus::new(PbusScript::StuckFrom(7));
            devices.analog = AnalogMaster::new(
                HostScript::StuckFrom(2),
                AnalogAsWritten::behind_the_sensor_s_power_on(),
            );
            devices
        },
        Loopback,
        Measured {
            tones: &[0x40],
            cover: [0x34, 0x40],
            written: MOVED,
        },
    );
    assert_eq!(result.map(|_| ()), Err(PhyFault));
    assert!(record.count() > 1, "{record:?}");
    assert_eq!(
        record.last_cause(),
        Some((WaitSite::TxIqField, crate::record::Cause::AnalogBus))
    );
}

fn parameters(initial_attenuation: i8, channel_6_dcode: [u8; 2]) -> PhyTxIqInitParameters {
    PhyTxIqInitParameters {
        capacitance: crate::tx::calibration::TxCapacitances::of([1, 2, 3, 4, 5, 6]),
        channel_6_dcode: DcodePair::read(channel_6_dcode[0], channel_6_dcode[1]),
        initial_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
            initial_attenuation,
        ),
        environment: ENVIRONMENT,
        reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
    }
}

/// The models of a root's run: the analog bytes as `space` gives them,
/// the synthesizer ready at once, the SAR's samples as `samples` says.
fn root_models<S: AnalogSpace>(
    space: S,
    samples: Samples,
) -> oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices<AsWritten, S> {
    let mut devices = crate::analog::rfpll::journal_tests::models(AT_ONCE, space);
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(0),
        samples,
    });
    devices
}

/// The vendor's read of a field `field`, its bus waits 20 µs each, ours:
/// the field's value, none where it did not end.
fn vendor_read<A: Answers, V>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    field: crate::analog::i2c::Field<V>,
) -> Option<u8> {
    analog_bus::read_field(
        analog_master(hardware),
        analog_bus::routed_field(field).expect("a host serves the block"),
        runs::poll(counter, Duration::from_micros(20)),
    )
    .ok()
}

/// The vendor's write of the byte at `address`, whole, its bus waits
/// 20 µs each, ours: whether it ended.
pub(in crate::target_port::journal_tests) fn vendor_write<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    address: Address,
    value: u8,
) -> bool {
    analog_bus::write_byte(
        analog_master(hardware),
        analog_bus::routed(address).expect("a host serves the block"),
        value,
        runs::poll(counter, Duration::from_micros(20)),
    )
    .is_ok()
}

/// The vendor's read of the D-codes (`phy_txiq_cal_init`'s): the first
/// code's source select, then the two codes of the source it names.
/// Whether it ended.
///
/// SOURCE: libphy `phy_txiq_cal_init`.
fn vendor_dcodes<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
) -> bool {
    use crate::analog::i2c::analog_i2c::rfpll::{
        dcode_0_source_select::{DCODE_0_SOURCE_SELECT, EXTERNAL_DCODE_0},
        dcode_1_source_select::EXTERNAL_DCODE_1,
        internal_dcode_0::INTERNAL_DCODE_0,
        internal_dcode_1::INTERNAL_DCODE_1,
    };
    let Some(select) = vendor_read(counter, hardware, DCODE_0_SOURCE_SELECT) else {
        return false;
    };
    let [first, second] = if select & 1 != 0 {
        [EXTERNAL_DCODE_0, EXTERNAL_DCODE_1]
    } else {
        [INTERNAL_DCODE_0, INTERNAL_DCODE_1]
    };
    vendor_read(counter, hardware, first).is_some()
        && vendor_read(counter, hardware, second).is_some()
}

/// What a root's run does: the D-codes' two bytes when it writes them,
/// then each phase's measurement.
struct Root {
    dcodes: Option<[u8; 2]>,
    phases: [Measured; 2],
}

/// The vendor's root (`phy_txiq_cal_init`): the table frequency 2 437 MHz
/// (`phy_set_channel_rfpll_freq_new(0x985, …, 0)`, no capacitor search);
/// the TX capacitance's byte 0xc3; the D-codes' bytes as `root` says; the
/// D-codes read back; the Initial phase; the temperature; the Loopback
/// phase. The frequency and the temperature are children with tests of
/// their own: they run here as they are. A step that does not end ends
/// it.
///
/// SOURCE: libphy `phy_txiq_cal_init`.
fn vendor_root<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    root: &Root,
) {
    use crate::analog::i2c::analog_i2c::rfpll::{
        dcode_0_source_select::EXTERNAL_DCODE_0, dcode_1_source_select::EXTERNAL_DCODE_1,
    };
    let mut record = PhyRecord::CLEAN;
    if crate::analog::rfpll::set_table_frequency::<_>(
        counter,
        hardware,
        crate::analog::rfpll::table_frequency!(0x985),
        &mut record,
        WaitSite::TxIqInitFrequency,
    )
    .is_err()
        || !vendor_byte(counter, hardware, 0xc3)
    {
        return;
    }
    if let Some([first, second]) = root.dcodes
        && !(vendor_write(counter, hardware, EXTERNAL_DCODE_0.address(), first)
            && vendor_write(counter, hardware, EXTERNAL_DCODE_1.address(), second))
    {
        return;
    }
    let [initial, loopback] = root.phases;
    if !vendor_dcodes(counter, hardware)
        || !vendor_calibration(counter, hardware, Initial, initial)
        || crate::analog::temperature::temperature(
            counter,
            hardware,
            &mut record,
            WaitSite::TxIqTemperature,
        )
        .is_err()
    {
        return;
    }
    let _ended = vendor_calibration(counter, hardware, Loopback, loopback);
}

/// The root over `make` with `parameters`, against the vendor's as `root`
/// says, compared without the tone word's reads: its result and its
/// record.
fn rooted<A: Answers>(
    make: impl Fn() -> A,
    parameters: PhyTxIqInitParameters,
    root: &Root,
) -> (Result<PhyTxIqInitOutcome, PhyFault>, PhyRecord) {
    runs::same_by(
        make,
        without_tone_word_reads,
        |counter, hardware, record| {
            toned(hardware);
            let mut place = PhyTxIqInitOutcome::UNMEASURED;
            let result =
                tx_iq_init::<_, _>(counter, hardware, &parameters, &mut place, record).map(|_| ());
            result.map(|()| place)
        },
        |counter, hardware| {
            toned(hardware);
            vendor_root(counter, hardware, root);
        },
    )
}

/// A phase whose search stops at once at `attenuation`, the cover's
/// powers equal, its inverted polarity at `inverted`.
fn still_at(inverted: u8, attenuation: u8) -> Measured {
    Measured {
        tones: std::vec![attenuation].leak(),
        cover: [inverted, attenuation],
        written: STILL,
    }
}

/// `phy_txiq_cal_init`: the TX capacitance's third byte with its two top bits, channel six's
/// D-codes with the external select when both are known (one zero writes
/// none), the source and both codes read back, the Initial phase at the
/// attenuation bounded to 0..=0x78, the temperature, the Loopback phase
/// 0x28 below it, saturating at zero.
#[test]
fn the_root_writes_its_bytes_and_runs_both_phases_at_their_attenuations() {
    let on_target = || {
        root_models(
            Synthesizer::SHORT.space(),
            Samples::Constant(at_power(0x40)),
        )
    };
    for (initial, dcode, dcodes, [first, second], external_dcode) in [
        (
            0x50,
            [0x21, 0x1e],
            Some([0x61, 0x5e]),
            [still_at(0x44, 0x50), still_at(0x1c, 0x28)],
            [0x21, 0x1e],
        ),
        // The signed attenuation bounded from both sides.
        (
            0x7f,
            [0x21, 0x1e],
            Some([0x61, 0x5e]),
            [still_at(0x6c, 0x78), still_at(0x44, 0x50)],
            [0x21, 0x1e],
        ),
        (
            0x78,
            [0x21, 0x1e],
            Some([0x61, 0x5e]),
            [still_at(0x6c, 0x78), still_at(0x44, 0x50)],
            [0x21, 0x1e],
        ),
        (
            -16,
            [0x21, 0x1e],
            Some([0x61, 0x5e]),
            [still_at(0, 0), still_at(0, 0)],
            [0x21, 0x1e],
        ),
        // The Loopback phase saturates at zero; one code zero writes
        // none, and the internal codes read zero.
        (
            0x10,
            [0x21, 0],
            None,
            [still_at(4, 0x10), still_at(0, 0)],
            [0, 0],
        ),
        (
            0x28,
            [0x21, 0],
            None,
            [still_at(0x1c, 0x28), still_at(0, 0)],
            [0, 0],
        ),
        (
            0x29,
            [0x21, 0],
            None,
            [still_at(0x1d, 0x29), still_at(0, 1)],
            [0, 0],
        ),
        (
            0x50,
            [0, 0x1e],
            None,
            [still_at(0x44, 0x50), still_at(0x1c, 0x28)],
            [0, 0],
        ),
    ] {
        let (result, record) = rooted(
            on_target,
            parameters(initial, dcode),
            &Root {
                dcodes,
                phases: [first, second],
            },
        );
        let outcome = result.expect("the root ends");
        assert_eq!(record, PhyRecord::CLEAN, "{initial:#x}");
        assert_eq!(
            (
                [outcome.correction.word(), outcome.loopback.word()],
                outcome.external_dcode.map(DcodePair::codes)
            ),
            ([0, 0], Some(external_dcode)),
            "{initial:#x} {dcode:?}"
        );
    }
}

/// The root's outcome holds each phase's coefficients in their order: the
/// first phase's cover moves, the second's stays.
#[test]
fn the_root_s_outcome_holds_each_phase_s_coefficients_in_order() {
    let target = at_power(0x40);
    let samples = listed(2 * (2 + 7 * 16), |conversion| match conversion {
        0 | 1 | 114 | 115 => target,
        2..114 => moving(conversion - 2),
        _ => sample_of_signal(40),
    });
    let (result, record) = rooted(
        || root_models(Synthesizer::SHORT.space(), samples),
        parameters(0x50, [0x21, 0x1e]),
        &Root {
            dcodes: Some([0x61, 0x5e]),
            phases: [
                Measured {
                    tones: &[0x50],
                    cover: [0x44, 0x50],
                    written: MOVED,
                },
                still_at(0x1c, 0x28),
            ],
        },
    );
    assert_eq!(
        result.map(|outcome| [outcome.correction.word(), outcome.loopback.word()]),
        Ok([0x10c4, 0])
    );
    assert_eq!(record, PhyRecord::CLEAN);
}

/// The D-codes' source select names the codes read: set, the external
/// codes beside it; clear, the internal ones.
#[test]
fn the_d_codes_are_read_from_the_source_their_select_names() {
    use crate::analog::i2c::analog_i2c::rfpll::{
        dcode_0_source_select::{DCODE_0_SOURCE_SELECT, Dcode0SourceSelect, EXTERNAL_DCODE_0},
        dcode_1_source_select::{DCODE_1_SOURCE_SELECT, Dcode1SourceSelect, EXTERNAL_DCODE_1},
        internal_dcode_0::INTERNAL_DCODE_0,
        internal_dcode_1::INTERNAL_DCODE_1,
    };
    for (select, second_select, codes) in [
        (
            Dcode0SourceSelect::External,
            Dcode1SourceSelect::External,
            [0x15, 0x2a],
        ),
        (
            Dcode0SourceSelect::Internal,
            Dcode1SourceSelect::Internal,
            [0x0b, 0x31],
        ),
    ] {
        let bytes =
            move |address: Address, _| {
                if address == EXTERNAL_DCODE_0.address() {
                    Some(EXTERNAL_DCODE_0.insert_truncated(
                        DCODE_0_SOURCE_SELECT.place(select.code()).apply(0),
                        0x15,
                    ))
                } else if address == EXTERNAL_DCODE_1.address() {
                    Some(EXTERNAL_DCODE_1.insert_truncated(
                        DCODE_1_SOURCE_SELECT.place(second_select.code()).apply(0),
                        0x2a,
                    ))
                } else if address == INTERNAL_DCODE_0.address() {
                    Some(INTERNAL_DCODE_0.insert_truncated(0, 0x0b))
                } else if address == INTERNAL_DCODE_1.address() {
                    Some(INTERNAL_DCODE_1.insert_truncated(0, 0x31))
                } else {
                    None
                }
            };
        let ran = same(
            || root_models(CountedSpace::new(bytes), Samples::Constant(0)),
            |counter, hardware, record| {
                crate::tx::iq::read_dcodes(counter, hardware, record, WaitSite::TxIqField)
            },
            |counter, hardware| assert!(vendor_dcodes(counter, hardware)),
        );
        assert_eq!(
            ran,
            (Ok(DcodePair::read(codes[0], codes[1])), PhyRecord::CLEAN),
            "{select:?}"
        );
    }
}

/// A temperature read between the phases that fails ends the root there
/// with the root's temperature site: a DAC outside the sensor's table.
#[test]
fn the_root_s_temperature_fault_keeps_its_site() {
    use crate::analog::i2c::analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;
    let bytes = |address: Address, earlier| {
        if address == I2C_SARADC_TSENS_DAC.address() {
            Some(I2C_SARADC_TSENS_DAC.insert_truncated(0, 1))
        } else {
            Synthesizer::SHORT.byte(address, earlier)
        }
    };
    let (result, record) = rooted(
        || root_models(CountedSpace::new(bytes), Samples::Constant(at_power(0x40))),
        parameters(0x50, [0x21, 0x1e]),
        &Root {
            dcodes: Some([0x61, 0x5e]),
            phases: [still_at(0x44, 0x50), still_at(0x1c, 0x28)],
        },
    );
    assert_eq!(result.map(|_| ()), Err(PhyFault));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::TxIqTemperature, Transaction::TemperatureDac(1)))
    );
}
