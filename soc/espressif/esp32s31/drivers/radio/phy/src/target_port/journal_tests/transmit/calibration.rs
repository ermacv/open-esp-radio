//! The TX calibration's environment, the power attenuation, the TX
//! capacitance's search and its root over the models, each against the
//! vendor's order written out on a journal of its own; the outcomes and
//! the records against the vendor's arithmetic.

use super::*;
use crate::record::ExhaustedWait;
use crate::tx::calibration::{
    PhyPowerAttenuationOutcome, PhyPowerAttenuationRequest, PhyTxCapOutcome, PhyTxCapParameters,
    PhyTxCapSearchOutcome, PhyTxCapSearchRequest, enter_tx_calibration, exit_tx_calibration,
};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;

/// A force test the record keeps at `site`.
fn ran_out(site: WaitSite, (selector, path, value): (Selector, PbusPath, u16)) -> ExhaustedWait {
    use oer_ip_espressif_fe_block::pbus::{ForceTest, PbusPoint};
    ExhaustedWait {
        site,
        transaction: Transaction::Pbus(ForceTest::new(PbusPoint::new(selector, path), value)),
    }
}

/// The vendor's power control tone (`phy_start_tx_tone_step`'s original
/// leaf) at `step` with the selector 0x80.
fn vendor_tone_at<A: Answers>(hardware: &mut Journalled<'_, '_, A>, step: u8) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .configure_power_control_tone(
            crate::journal_runs::selector(0x80),
            crate::journal_runs::attenuation(step),
        );
}

mod environment {
    use super::*;

    const SITE: WaitSite = WaitSite::TxCapEnvironment;

    #[test]
    fn the_environment_enters_and_leaves_in_the_vendor_s_order() {
        let (result, record) = same(
            || devices(Conversion::After(0), IDLE),
            |counter, hardware, record| {
                (
                    enter_tx_calibration(counter, hardware, ENVIRONMENT, record, SITE),
                    exit_tx_calibration::<_>(counter, hardware, record, SITE),
                )
            },
            |counter, hardware| {
                assert!(vendor_entry(counter, hardware, ENVIRONMENT));
                vendor_exit(counter, hardware);
            },
        );
        assert_eq!(result, (Ok(()), Ok(())));
        assert_eq!(record, PhyRecord::CLEAN);
    }

    /// A force test of the entry that runs out ends it there: no force
    /// test after it, the path not turned on, the command at the site.
    #[test]
    fn a_force_test_that_runs_out_ends_the_entry_there() {
        for (stuck, &force) in debug_forces(ENVIRONMENT).iter().enumerate() {
            let (result, record) = same(
                || devices(Conversion::After(0), PbusScript::StuckFrom(stuck)),
                |counter, hardware, record| {
                    enter_tx_calibration(counter, hardware, ENVIRONMENT, record, SITE)
                },
                |counter, hardware| {
                    assert!(!vendor_entry(counter, hardware, ENVIRONMENT));
                },
            );
            assert_eq!(result, Err(PhyFault), "{stuck}");
            assert_eq!(record.count(), 1, "{stuck}");
            assert_eq!(record.last(), Some(ran_out(SITE, force)), "{stuck}");
        }
    }

    /// The exit runs every write: a force test that runs out leaves the
    /// ones after it published and PBUS back in its work mode; its answer
    /// is the first fault, every one at the site.
    #[test]
    fn the_exit_runs_every_write_and_answers_its_first_fault() {
        let all = work_forces();
        for stuck in 0..all.len() {
            let (result, record) = same(
                || devices(Conversion::After(0), PbusScript::StuckFrom(stuck)),
                |counter, hardware, record| {
                    exit_tx_calibration::<_>(counter, hardware, record, SITE)
                },
                vendor_exit,
            );
            assert_eq!(result, Err(PhyFault), "{stuck}");
            assert_eq!(usize::from(record.count()), all.len() - stuck, "{stuck}");
            assert_eq!(
                record.last(),
                Some(ran_out(SITE, all[all.len() - 1])),
                "{stuck}"
            );
        }
    }
}

mod power_attenuation {
    use super::*;

    fn request(initial_attenuation: u8) -> PhyPowerAttenuationRequest {
        PhyPowerAttenuationRequest {
            tone_selector: crate::hardware::ToneSelector::Calibration,
            initial_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
                initial_attenuation.cast_signed(),
            ),
            target_power: crate::calibration::estimator::QuarterDb::new(0),
            reference_codes: crate::ReferenceCodes::halfwords(LOW_REFERENCE_CODES),
        }
    }

    /// The SAR's samples of iterations whose measured powers are
    /// `powers`, each the two conversions of its iteration, the last
    /// repeated.
    fn of_powers(powers: &[i16]) -> Samples {
        let samples: std::vec::Vec<u16> = powers
            .iter()
            .flat_map(|&power| [sample_of(power); 2])
            .collect();
        Samples::Listed(samples.leak())
    }

    /// The run over iterations whose measured powers are `powers`, against
    /// the vendor's iterations at `tones`: each the tone at its
    /// attenuation, then two conversions with the arm kept.
    fn attenuate(
        initial: u8,
        powers: &[i16],
        tones: &[u8],
    ) -> Result<PhyPowerAttenuationOutcome, PhyFault> {
        let samples = of_powers(powers);
        let (result, record) = same(
            || sampled(Conversion::After(0), samples, IDLE),
            |counter, hardware, record| {
                crate::tx::calibration::power_attenuation::<_>(
                    counter,
                    hardware,
                    request(initial),
                    record,
                    WaitSite::TxCap,
                )
            },
            |counter, hardware| {
                for &step in tones {
                    // `phy_get_power_atten`: the tone step, then 2 µs.
                    vendor_tone_at(hardware, step);
                    settle(counter, Duration::from_micros(2));
                    assert!(
                        vendor_average(
                            counter,
                            hardware,
                            2,
                            crate::tx::sar::ReadyPoll::Tone,
                            crate::tx::sar::ToneArm::Kept
                        )
                        .is_some()
                    );
                }
            },
        );
        assert_eq!(record, PhyRecord::CLEAN);
        result
    }

    fn ended(attenuation: u8, iterations: u8) -> Result<PhyPowerAttenuationOutcome, PhyFault> {
        Ok(PhyPowerAttenuationOutcome {
            attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
                attenuation.cast_signed(),
            ),
            iterations,
        })
    }

    /// `phy_get_power_atten`'s window: an error within ±3 ends at once, at
    /// the attenuation measured.
    #[test]
    fn an_error_within_three_ends_at_once() {
        for error in [-3, 0, 3] {
            assert_eq!(attenuate(40, &[error], &[40]), ended(40, 1), "{error}");
        }
    }

    /// The bounds' edges: a next attenuation of 120 or of 0 is measured
    /// again; 121 returns 120 and -1 returns 0 at once, unmeasured.
    #[test]
    fn a_next_attenuation_on_a_bound_is_measured_and_one_past_it_returns() {
        // 116 + 4 is 120: measured again, its error 0 ends there.
        assert_eq!(attenuate(116, &[4, 0], &[116, 120]), ended(120, 2));
        // 117 + 4 is 121: 120 at once.
        assert_eq!(attenuate(117, &[4, 0], &[117]), ended(120, 1));
        // 3 + (-4 * 3 / 4) is 0: measured again.
        assert_eq!(attenuate(3, &[-4, 0], &[3, 0]), ended(0, 2));
        // 3 + (-6 * 3 / 4) is -1: 0 at once.
        assert_eq!(attenuate(3, &[-6, 0], &[3]), ended(0, 1));
    }

    /// Outside it, a positive error moves the attenuation by itself and a
    /// negative one by three quarters of it, toward zero.
    #[test]
    fn an_error_past_three_moves_the_attenuation() {
        for (error, next) in [(4, 44), (5, 45), (-4, 37), (-5, 37), (-8, 34)] {
            assert_eq!(
                attenuate(40, &[error, 0], &[40, next]),
                ended(next, 2),
                "{error}"
            );
        }
    }

    /// A move past 120 or below 0 returns that bound at once: no further
    /// tone or conversion, as rev0 ROM `phy_get_power_atten` (+0x10c,
    /// +0x110 to its epilogue). An attenuation at 120 that a positive
    /// error moves on returns 120 the same way.
    #[test]
    fn a_move_past_zero_or_one_hundred_twenty_returns_that_bound_at_once() {
        assert_eq!(attenuate(118, &[10, 0], &[118]), ended(120, 1));
        assert_eq!(attenuate(2, &[-10, 0], &[2]), ended(0, 1));
        assert_eq!(attenuate(120, &[10, 11, 0], &[120]), ended(120, 1));
    }

    /// A power that rose while the attenuation rose sends the attenuation
    /// 20 below the one before.
    #[test]
    fn a_power_rising_with_the_attenuation_steps_back_twenty_below_the_last() {
        assert_eq!(attenuate(40, &[4, 5, 0], &[40, 44, 25]), ended(25, 3));
        // A power that did not rise keeps the attenuation measured.
        assert_eq!(attenuate(40, &[4, 4, 0], &[40, 44, 48]), ended(48, 3));
    }

    /// Six iterations at most: the attenuation the last one moved to.
    #[test]
    fn six_iterations_at_most_end_at_the_last_move() {
        assert_eq!(attenuate(40, &[4], &[40, 44, 48, 52, 56, 60]), ended(64, 6));
    }

    #[test]
    fn a_conversion_that_never_reads_ready_is_the_attenuation_s_fault() {
        let (result, record) = same(
            || devices(Conversion::Never, IDLE),
            |counter, hardware, record| {
                crate::tx::calibration::power_attenuation::<_>(
                    counter,
                    hardware,
                    request(40),
                    record,
                    WaitSite::TxCap,
                )
            },
            |counter, hardware| {
                vendor_tone_at(hardware, 40);
                settle(counter, Duration::from_micros(2));
                assert!(
                    vendor_average(
                        counter,
                        hardware,
                        2,
                        crate::tx::sar::ReadyPoll::Tone,
                        crate::tx::sar::ToneArm::Kept
                    )
                    .is_none()
                );
            },
        );
        assert_eq!(result, Err(PhyFault));
        assert_eq!(record.count(), 1);
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxCap, crate::record::Cause::SarReady))
        );
    }
}

/// The vendor's search of one channel (`phy_tx_cap_init`'s): the tone at
/// `step`; each bank's candidates from its largest, 7 and 13, down to 0,
/// each written and measured by one tone conversion; its best of `best`
/// written; then the tone stopped. A write or a conversion that does not
/// end ends it, the tone left: whether it ended.
///
/// SOURCE: libphy `phy_tx_cap_init`.
fn vendor_search<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    step: u8,
    cleared: crate::tx::sar::ToneArm,
    best: [u8; 2],
) -> bool {
    vendor_tone_at(hardware, step);
    for (bank, largest) in [(0, 7), (1, 13)] {
        for value in (0..=largest).rev() {
            if !vendor_field(counter, hardware, capacitance(bank, value))
                || vendor_conversion(counter, hardware, crate::tx::sar::ReadyPoll::Tone, cleared)
                    .is_none()
            {
                return false;
            }
        }
        if !vendor_field(
            counter,
            hardware,
            capacitance(bank, best[usize::from(bank)]),
        ) {
            return false;
        }
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .stop_power_detector_tone();
    true
}

mod tx_cap {
    use super::*;

    const ATTENUATION: u8 = 40;

    fn request() -> PhyTxCapSearchRequest {
        PhyTxCapSearchRequest {
            tone_selector: crate::hardware::ToneSelector::Calibration,
            attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
                ATTENUATION.cast_signed(),
            ),
        }
    }

    /// The search over `models` against the vendor's with the bests
    /// `best`: its result and its record.
    fn search(
        models: impl Fn() -> Devices,
        best: [u8; 2],
    ) -> (Result<PhyTxCapSearchOutcome, PhyFault>, PhyRecord) {
        same(
            models,
            |counter, hardware, record| {
                crate::tx::calibration::tx_cap_search::<_>(
                    counter,
                    hardware,
                    request(),
                    record,
                    WaitSite::TxCap,
                )
            },
            |counter, hardware| {
                let _ended = vendor_search(
                    counter,
                    hardware,
                    ATTENUATION,
                    crate::tx::sar::ToneArm::Kept,
                    best,
                );
            },
        )
    }

    /// Each bank's best is the candidate of its largest sample; the first
    /// of equal samples, the larger candidate, stays.
    #[test]
    fn each_bank_s_best_is_its_largest_sample_s_candidate() {
        // Conversions 0 to 7 measure the low bank's 7 down to 0, 8 to 21
        // the high bank's 13 down to 0.
        for (peaks, best) in [
            (&[(5, 9), (12, 9)][..], [2, 9]),
            (&[(0, 9), (8, 9)][..], [7, 13]),
            (&[(7, 9), (21, 9)][..], [0, 0]),
            (&[(3, 9), (4, 9), (10, 9), (11, 9)][..], [4, 11]),
            (&[][..], [7, 13]),
        ] {
            let samples: std::vec::Vec<u16> = (0..22)
                .map(|conversion| {
                    peaks
                        .iter()
                        .find(|(at, _)| *at == conversion)
                        .map_or(0x100, |(_, sample)| 0x100 + sample)
                })
                .collect();
            let samples = Samples::Listed(samples.leak());
            assert_eq!(
                search(|| sampled(Conversion::After(0), samples, IDLE), best),
                (
                    Ok(PhyTxCapSearchOutcome {
                        capacitance: crate::tx::calibration::TxCapacitance::of(best[0], best[1])
                    }),
                    PhyRecord::CLEAN
                ),
                "{peaks:?}"
            );
        }
    }

    /// A conversion that never reads ready, or a field's write whose host
    /// never answers, ends the search there: the tone stays for the
    /// environment's take-down.
    #[test]
    fn a_fault_ends_the_search_where_it_happened() {
        let (result, record) = search(|| devices(Conversion::Never, IDLE), [7, 13]);
        assert_eq!(result, Err(PhyFault));
        assert_eq!(record.count(), 1);
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxCap, crate::record::Cause::SarReady))
        );
        for stuck in [0, 1, 2, 15, 16, 17] {
            let host = || {
                // Every sample alike: each bank's best is its largest.
                let mut models = sampled(Conversion::After(0), Samples::Constant(0x100), IDLE);
                models.analog = AnalogMaster::new(
                    HostScript::StuckFrom(stuck),
                    AnalogAsWritten::behind_the_sensor_s_power_on(),
                );
                models
            };
            let (result, record) = search(host, [7, 13]);
            assert_eq!(result, Err(PhyFault), "{stuck}");
            assert_eq!(record.count(), 1, "{stuck}");
            assert_eq!(
                record.last_cause(),
                Some((WaitSite::TxCapField, crate::record::Cause::AnalogBus)),
                "{stuck}"
            );
        }
    }

    fn parameters() -> PhyTxCapParameters {
        PhyTxCapParameters {
            environment: ENVIRONMENT,
            reference_codes: crate::ReferenceCodes::halfwords(LOW_REFERENCE_CODES),
        }
    }

    /// The vendor's `phy_tx_cap_init`: in the environment, for channels 1,
    /// 6 and 11 the table frequency, both fields at their largest, on the
    /// first the power attenuation, then the search at the attenuation
    /// found with the bests `best`; the environment left on every way out.
    /// The table frequency and the attenuation are children with tests of
    /// their own: they run here as they are.
    ///
    /// SOURCE: libphy `phy_tx_cap_init`.
    fn vendor_tx_cap<A: Answers>(
        counter: &runs::RunCounter<'_, A>,
        hardware: &mut Journalled<'_, '_, A>,
        clear: crate::tx::sar::ToneArm,
        best: [u8; 2],
    ) {
        if vendor_entry(counter, hardware, ENVIRONMENT) {
            let mut record = PhyRecord::CLEAN;
            let mut attenuation = crate::tx::calibration::INITIAL_ATTENUATION;
            for (index, code) in [1, 6, 11].into_iter().enumerate() {
                if crate::analog::rfpll::set_table_frequency::<_>(
                    counter,
                    hardware,
                    crate::analog::rfpll::TableFrequency::new(code).expect("a channel"),
                    &mut record,
                    WaitSite::TxCapFrequency,
                )
                .is_err()
                    || !vendor_field(counter, hardware, capacitance(0, 7))
                    || !vendor_field(counter, hardware, capacitance(1, 13))
                {
                    break;
                }
                if index == 0 {
                    match crate::tx::calibration::power_attenuation::<_>(
                        counter,
                        hardware,
                        PhyPowerAttenuationRequest {
                            tone_selector: crate::hardware::ToneSelector::Calibration,
                            // SOURCE: `phy_param[24]`, 0x50.
                            initial_attenuation:
                                crate::tx::calibration::ToneAttenuation::from_quarters(0x50),
                            target_power: crate::calibration::estimator::QuarterDb::new(0x28),
                            reference_codes: crate::ReferenceCodes::halfwords(LOW_REFERENCE_CODES),
                        },
                        &mut record,
                        WaitSite::TxCap,
                    ) {
                        Ok(outcome) => attenuation = outcome.attenuation,
                        Err(_) => break,
                    }
                }
                if !vendor_search(
                    counter,
                    hardware,
                    attenuation.quarters().cast_unsigned(),
                    clear,
                    best,
                ) {
                    break;
                }
            }
        }
        vendor_exit(counter, hardware);
    }

    /// The capacitance over `models` against the vendor's: its result and
    /// its record.
    fn capacitance_over(
        models: impl Fn() -> Devices,
    ) -> (Result<PhyTxCapOutcome, PhyFault>, PhyRecord) {
        same(
            models,
            |counter, hardware, record| {
                crate::tx::calibration::tx_cap::<_>(
                    counter,
                    hardware,
                    &parameters(),
                    record,
                    WaitSite::TxCap,
                )
            },
            |counter, hardware| {
                vendor_tx_cap(counter, hardware, crate::tx::sar::ToneArm::Kept, [7, 13])
            },
        )
    }

    /// Every sample of a power alike.
    fn at_power(power: i16) -> impl Fn() -> Devices {
        let sample = sample_of(power);
        move || sampled(Conversion::After(0), Samples::Constant(sample), IDLE)
    }

    /// `phy_tx_cap_init`: in the environment, for channels 1, 6 and 11 the
    /// table frequency, both fields at their largest, on the first the
    /// power attenuation, then the search at the attenuation found; the
    /// environment left at the end.
    #[test]
    fn the_capacitance_visits_its_three_channels_in_the_environment() {
        // Every sample alike: the attenuation's first measurement is
        // within its window, and each bank keeps its largest.
        assert_eq!(
            capacitance_over(at_power(0x28)),
            (
                Ok(PhyTxCapOutcome {
                    capacitance: crate::tx::calibration::TxCapacitances::of([7, 13, 7, 13, 7, 13]),
                    attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(0x50),
                }),
                PhyRecord::CLEAN
            ),
        );
    }

    /// `phy_tx_cap_init`'s attenuation aims at 0x28 from its initial 0x50:
    /// a power three from the aim on either side ends the attenuation at
    /// once, four below moves it. The searches run at the attenuation
    /// found.
    #[test]
    fn the_attenuation_aims_at_forty_and_the_searches_run_at_it() {
        let attenuation = |power| {
            capacitance_over(at_power(power))
                .0
                .map(|outcome| outcome.attenuation.quarters())
        };
        for power in [0x25, 0x2b] {
            assert_eq!(attenuation(power), Ok(0x50), "{power}");
        }
        assert_ne!(attenuation(0x24), Ok(0x50));
        assert_ne!(attenuation(0x10), Ok(0x50));
    }

    /// A frequency never ready is the capacitance's fault at its frequency
    /// site.
    #[test]
    fn a_frequency_never_ready_is_the_fault_at_its_site() {
        let (result, record) = capacitance_over(|| {
            let mut models = devices(Conversion::After(0), IDLE);
            models.fe.frequency =
                FrequencySynthesizer::with_readiness(0, FrequencyReadiness::Never);
            models
        });
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::TxCapFrequency,
                transaction: Transaction::FrequencyReady,
            })
        );
    }

    /// The environment is left on every way out: a force test of its
    /// entry that runs out, a conversion that never reads ready.
    #[test]
    fn the_environment_is_left_on_every_way_out() {
        let (result, record) =
            capacitance_over(|| devices(Conversion::After(0), PbusScript::StuckFrom(3)));
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxCapEnvironment, crate::record::Cause::Pbus))
        );
        let (result, record) = capacitance_over(|| devices(Conversion::Never, IDLE));
        assert_eq!(result, Err(PhyFault));
        assert_eq!(record.count(), 1);
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxCap, crate::record::Cause::SarReady))
        );
    }
}

/// A table frequency switches to its own index: channels 1, 6 and 11 are
/// 2 412, 2 437 and 2 462 MHz.
#[test]
fn a_table_frequency_switches_to_its_own_index() {
    for (code, index) in [(1, 12), (6, 37), (11, 62)] {
        let mut log = JournalLog::new(devices(Conversion::After(0), IDLE));
        let (result, _) = journalled(&mut log, |counter, hardware, record| {
            crate::analog::rfpll::set_table_frequency::<_>(
                counter,
                hardware,
                crate::analog::rfpll::TableFrequency::new(code).expect("a channel of the table"),
                record,
                WaitSite::TxCapFrequency,
            )
        });
        assert_eq!(result, Ok(()), "{code}");
        assert_eq!(
            log.answers().fe.frequency.channel_index(),
            Some(index),
            "{code}"
        );
    }
}
