//! The power control point and the TX power over the models, each against
//! the vendor's order written out on a journal of its own; the outcomes
//! and the records against the vendor's arithmetic.

use super::*;
use crate::record::ExhaustedWait;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
    AnalogAsWritten, AnalogMaster, HostScript,
};

/// A SAR sample two of whose measurements a point averages to `level` with
/// `codes` and the offset 360: `phy_rfcal_pwrctrl`'s average of two
/// `phy_tx_power_db` values, read back.
fn sample_of_level(level: i16, codes: [i16; 2]) -> u16 {
    (0..0x2000)
        .find(|&sample| {
            let db = crate::tx::calibration::phy_tx_power_db(
                oer_ip_espressif_fe_block::power_detector::SarCode::new(sample),
                crate::ReferenceCodes::halfwords(codes),
            )
            .get();
            (db.wrapping_mul(2).wrapping_add(4) >> 3).max(0) == level
        })
        .expect("a sample of that level")
}

mod power_control_point {
    use super::*;
    use crate::tx::power::{PhyPowerControlPointOutcome, PhyPowerControlPointRequest};

    /// The measured levels reach 0..=56 with these codes: errors from -26
    /// to 30 can be read.
    const TARGET: i16 = 26;

    fn request(base: i8, serial: i8) -> PhyPowerControlPointRequest {
        PhyPowerControlPointRequest {
            target: crate::calibration::estimator::QuarterDb::new(TARGET),
            tone_selector: crate::hardware::ToneSelector::Calibration,
            base_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(base),
            initial_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
                base + serial,
            ),
            reference_codes: crate::ReferenceCodes::halfwords(LOW_REFERENCE_CODES),
        }
    }

    /// The point over iterations whose errors are `errors`, the last
    /// repeated, against the vendor's iterations at `tones`, the arm cleared
    /// (`phy_tx_pwctrl_init_cal_new` forces `phy_param[0x1aa]` to 1): its
    /// outcome.
    fn point(
        base: i8,
        serial: i8,
        errors: &[i16],
        tones: &[u8],
    ) -> Result<PhyPowerControlPointOutcome, PhyFault> {
        // Each iteration: two measurements of two conversions.
        let samples: std::vec::Vec<u16> = errors
            .iter()
            .flat_map(|&error| [sample_of_level(TARGET + error, LOW_REFERENCE_CODES); 4])
            .collect();
        let samples = Samples::Listed(samples.leak());
        {
            let (result, record) = same(
                || sampled(Conversion::After(0), samples, IDLE),
                |counter, hardware, record| {
                    crate::tx::power::power_control_point::<_>(
                        counter,
                        hardware,
                        request(base, serial),
                        record,
                        WaitSite::TxPower,
                    )
                },
                |counter, hardware| {
                    assert!(vendor_point(
                        counter,
                        hardware,
                        0x80,
                        tones,
                        crate::tx::sar::ToneArm::Cleared
                    ));
                },
            );
            assert_eq!(record, PhyRecord::CLEAN);
            result
        }
    }

    fn ended(
        base: i8,
        attenuation: u8,
        iterations: u8,
    ) -> Result<PhyPowerControlPointOutcome, PhyFault> {
        Ok(PhyPowerControlPointOutcome {
            correction: crate::tx::power::CurvePoint::new(
                (attenuation.cast_signed() - base).max(-24),
            ),
            attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(
                attenuation.cast_signed(),
            ),
            iterations,
        })
    }

    /// No error converges from the second iteration on, not at the first.
    #[test]
    fn no_error_converges_from_the_second_iteration() {
        assert_eq!(point(20, 4, &[0], &[24, 24]), ended(20, 24, 2));
    }

    /// An error moves the serial error by itself and, outside ±2, back by
    /// a quarter of it, rounded down.
    #[test]
    fn an_error_moves_the_serial_error_by_itself_and_past_two_back_by_a_quarter() {
        for (error, next) in [(2, 26), (-2, 22), (3, 27), (-3, 22), (8, 30), (-8, 18)] {
            assert_eq!(
                point(20, 4, &[error, 0], &[24, next]),
                ended(20, next, 2),
                "{error}"
            );
        }
    }

    /// An error is held within ±24.
    #[test]
    fn an_error_is_held_within_twenty_four() {
        // 30 is held at 24: 4 + 24 - 6.
        assert_eq!(point(20, 4, &[30, 0], &[24, 42]), ended(20, 42, 2));
    }

    /// The bounds exactly: 24 and -24 are kept, 25 and -25 held at them.
    /// An error enters the serial error as `error - (error >> 2)`, which is
    /// 18 for both 23 and 24, and -18 for both -24 and -25: a bound of 23
    /// or of -25 moves nothing these cases or any other can see.
    #[test]
    fn the_error_s_bounds_are_kept_exactly() {
        for (error, next) in [(24, 42), (25, 42), (-24, 6), (-25, 6), (-26, 6)] {
            assert_eq!(
                point(20, 4, &[error, 0], &[24, next]),
                ended(20, next, 2),
                "{error}"
            );
        }
    }

    /// One below after one above converges at once.
    #[test]
    fn minus_one_after_one_converges() {
        assert_eq!(point(20, 4, &[1, -1], &[24, 25]), ended(20, 25, 2));
        // The first error is measured against 2: minus one does not stop it.
        assert_eq!(point(20, 4, &[-1, 0], &[24, 23]), ended(20, 23, 2));
    }

    /// An attenuation of 0 with a negative error, or of 100 with a
    /// positive one, ends the point.
    #[test]
    fn the_attenuation_s_limits_end_the_point() {
        assert_eq!(point(0, 0, &[-5], &[0]), ended(0, 0, 1));
        assert_eq!(point(90, 10, &[5], &[100]), ended(90, 100, 1));
        // The limit with an error toward it goes on, and so does the
        // limit with no error at the first iteration.
        assert_eq!(point(0, 0, &[5, 0], &[0, 4]), ended(0, 4, 2));
        assert_eq!(point(0, 0, &[0], &[0, 0]), ended(0, 0, 2));
        assert_eq!(point(90, 10, &[0], &[100, 100]), ended(90, 100, 2));
    }

    /// A start below zero is held at 0 for the tone alone: the error moves it from where it stood.
    /// No calibration gives one ([`crate::tx::calibration::ToneAttenuation`]); what the vendor makes
    /// of it was read off a run.
    ///
    /// SOURCE(esp32s31): `phy_tx_pwctrl_init_cal_new` from `phy_param[24]` = 255 and 236 over a
    /// silent detector, each error held at 24: 0, 17, 35, 53, 71, 89, 100 and 0, 0, 16, 34, 52, 70,
    /// 88, 100.
    #[test]
    fn a_start_below_zero_is_read_with_its_sign() {
        assert_eq!(
            point(20, -21, &[-26], &[0]),
            ended(20, 0, 1),
            "no less than none"
        );
        let hot = &[24][..];
        assert_eq!(
            point(20, -21, hot, &[0, 17, 35, 53, 71, 89, 100]),
            ended(20, 100, 7)
        );
        assert_eq!(
            point(20, -40, hot, &[0, 0, 16, 34, 52, 70, 88, 100]),
            ended(20, 100, 8)
        );
    }

    /// A point asks for 100 at the most, however much stands before it.
    #[test]
    fn an_attenuation_above_a_hundred_asks_for_a_hundred() {
        assert_eq!(point(100, 20, &[0], &[100, 100]), ended(100, 100, 2));
    }

    /// Ten iterations at most; the correction is held at -24 from below.
    #[test]
    fn ten_iterations_at_most_and_a_correction_held_at_minus_twenty_four() {
        let tones: std::vec::Vec<u8> = (0..10).map(|iteration| 24 + 3 * iteration).collect();
        assert_eq!(point(20, 4, &[3], &tones), ended(20, 51, 10));
        assert_eq!(point(50, -40, &[0], &[10, 10]), ended(50, 10, 2));
    }

    #[test]
    fn a_conversion_that_never_reads_ready_leaves_the_tone() {
        let (result, record) = same(
            || devices(Conversion::Never, IDLE),
            |counter, hardware, record| {
                crate::tx::power::power_control_point::<_>(
                    counter,
                    hardware,
                    request(20, 4),
                    record,
                    WaitSite::TxPower,
                )
            },
            |counter, hardware| {
                assert!(!vendor_point(
                    counter,
                    hardware,
                    0x80,
                    &[24],
                    crate::tx::sar::ToneArm::Cleared
                ));
            },
        );
        assert_eq!(result, Err(PhyFault));
        assert_eq!(record.count(), 1);
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxPower, crate::record::Cause::SarReady))
        );
    }
}

mod tx_power {
    use super::*;
    use crate::tx::power::{PhyTxPowerMode, PhyTxPowerOutcome, PhyTxPowerParameters};

    const CAPACITANCE: crate::tx::calibration::TxCapacitances =
        crate::tx::calibration::TxCapacitances::of([0, 1, 2, 3, 4, 5]);
    const BLUETOOTH: PhyTxPowerMode = PhyTxPowerMode::Bluetooth;

    fn parameters() -> PhyTxPowerParameters {
        PhyTxPowerParameters {
            environment: ENVIRONMENT,
            capacitance: CAPACITANCE,
            initial_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(40),
            reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
        }
    }

    /// The models of a run in `mode`: every point's measurement at its
    /// target (56, `phy_param` adjusting it by 0); in Wi-Fi's graph the reference codes' eight
    /// conversions before them, measured at [`REFERENCE_CODES`].
    fn models(mode: PhyTxPowerMode, ready: Conversion, pbus: PbusScript) -> Devices {
        let level = sample_of_level(56, REFERENCE_CODES);
        let samples: std::vec::Vec<u16> = match mode {
            PhyTxPowerMode::Wifi => REFERENCE_CODES
                .iter()
                .flat_map(|&code| [u16::try_from(code).expect("a code"); 4])
                .chain([level])
                .collect(),
            PhyTxPowerMode::Bluetooth => std::vec![level],
        };
        sampled(ready, Samples::Listed(samples.leak()), pbus)
    }

    /// The vendor's `phy_tx_pwctrl_init_cal_new` in `mode`, its points
    /// converging at their second iteration at `attenuations`: in Wi-Fi's
    /// graph within the environment, for channels 1, 6 and 11 the table
    /// frequency and the capacitance's byte (the channel's low bank, its
    /// top two bits set), on the first the reference codes; in
    /// Bluetooth's, channel six's byte first, then each channel's table
    /// frequency; then the point at the mode's tone, the arm cleared. A
    /// step that does not end ends it; Wi-Fi's environment is left on every
    /// way out. The table frequency is a child with tests of its own: it
    /// runs here as it is.
    ///
    /// SOURCE: libphy `phy_tx_pwctrl_init_cal_new`, `phy_bt_tx_gain_init`.
    fn vendor_tx_power<A: Answers>(
        counter: &runs::RunCounter<'_, A>,
        hardware: &mut Journalled<'_, '_, A>,
        mode: PhyTxPowerMode,
        clear: crate::tx::sar::ToneArm,
        attenuations: [u8; 3],
    ) {
        let graph = |counter: &runs::RunCounter<'_, A>, hardware: &mut Journalled<'_, '_, A>| {
            let mut record = PhyRecord::CLEAN;
            let selector = match mode {
                PhyTxPowerMode::Wifi => 0x80,
                PhyTxPowerMode::Bluetooth => {
                    if !vendor_byte(counter, hardware, 0xc2) {
                        return;
                    }
                    // `phy_param[3]`.
                    0x20
                }
            };
            for ((code, byte), attenuation) in [(1, 0xc0), (6, 0xc2), (11, 0xc4)]
                .into_iter()
                .zip(attenuations)
            {
                if crate::analog::rfpll::set_table_frequency::<_>(
                    counter,
                    hardware,
                    crate::analog::rfpll::TableFrequency::new(code).expect("a channel"),
                    &mut record,
                    WaitSite::TxPowerFrequency,
                )
                .is_err()
                {
                    return;
                }
                if mode == PhyTxPowerMode::Wifi {
                    if !vendor_byte(counter, hardware, byte) {
                        return;
                    }
                    if code == 1 {
                        if !vendor_reference_codes(
                            counter,
                            hardware,
                            crate::tx::sar::ReadyPoll::Tone,
                            clear,
                        ) {
                            return;
                        }
                        // `phy_tx_pwctrl_init_cal_new`: the channel and its
                        // capacitance again, after `phy_pwdet_ref_code`.
                        if crate::analog::rfpll::set_table_frequency::<_>(
                            counter,
                            hardware,
                            crate::analog::rfpll::TableFrequency::new(code).expect("a channel"),
                            &mut record,
                            WaitSite::TxPowerFrequency,
                        )
                        .is_err()
                            || !vendor_byte(counter, hardware, byte)
                        {
                            return;
                        }
                    }
                }
                if !vendor_point(
                    counter,
                    hardware,
                    selector,
                    &[attenuation, attenuation],
                    crate::tx::sar::ToneArm::Cleared,
                ) {
                    return;
                }
            }
        };
        match mode {
            PhyTxPowerMode::Wifi => {
                if vendor_entry(counter, hardware, ENVIRONMENT) {
                    graph(counter, hardware);
                }
                vendor_exit(counter, hardware);
            }
            PhyTxPowerMode::Bluetooth => graph(counter, hardware),
        }
    }

    /// The TX power in `mode` over `make` against the vendor's: its result
    /// and its record.
    fn run(
        make: impl Fn() -> Devices,
        mode: PhyTxPowerMode,
    ) -> (Result<PhyTxPowerOutcome, PhyFault>, PhyRecord) {
        same(
            make,
            |counter, hardware, record| {
                let mut place = PhyTxPowerOutcome::UNMEASURED;
                crate::tx::power::tx_power::<_>(
                    counter,
                    hardware,
                    &parameters(),
                    mode,
                    &mut place,
                    record,
                    WaitSite::TxPower,
                )
                // COPY: the comparison takes the place's value.
                .map(|written| written.place().clone())
            },
            |counter, hardware| {
                vendor_tx_power(
                    counter,
                    hardware,
                    mode,
                    crate::tx::sar::ToneArm::Kept,
                    [40, 40, 42],
                )
            },
        )
    }

    /// A frequency never ready is the TX power's fault at its frequency
    /// site, in either mode.
    #[test]
    fn a_frequency_never_ready_is_the_fault_at_its_site() {
        for mode in [PhyTxPowerMode::Wifi, BLUETOOTH] {
            let (result, record) = run(
                || {
                    let mut devices = models(mode, Conversion::After(0), IDLE);
                    devices.fe.frequency =
                        FrequencySynthesizer::with_readiness(0, FrequencyReadiness::Never);
                    devices
                },
                mode,
            );
            assert_eq!(result, Err(PhyFault), "{mode:?}");
            assert_eq!(
                record.last(),
                Some(ExhaustedWait {
                    site: if mode == BLUETOOTH {
                        WaitSite::BluetoothTxPowerFrequency
                    } else {
                        WaitSite::TxPowerFrequency
                    },
                    transaction: Transaction::FrequencyReady,
                }),
                "{mode:?}"
            );
        }
    }

    /// `phy_tx_pwctrl_init_cal_new` in Wi-Fi's graph: in the environment,
    /// for channels 1, 6 and 11 the table frequency and the capacitance's
    /// byte (the channel's low bank, its top two bits set); on the first,
    /// the reference tone and the two reference codes of four conversions
    /// each with their controls 0, 0x5555, then 0xaaaa, then the table
    /// frequency and the byte again; then the point.
    #[test]
    fn wi_fi_s_graph_visits_its_three_channels_in_the_environment() {
        let (result, record) = run(
            || models(PhyTxPowerMode::Wifi, Conversion::After(0), IDLE),
            PhyTxPowerMode::Wifi,
        );
        assert_eq!(record, PhyRecord::CLEAN);
        // The points: -12 at 40; -12 at 40, +2 on the second; -10 at 42.
        // The first lies below 0..=16: every point shifts by its
        // distance from 12, -24.
        assert_eq!(
            result,
            Ok(PhyTxPowerOutcome {
                reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
                power_curve: crate::GainCurve::quarters([12, 14, 14]),
                point_corrections: crate::CurveCorrections::quarters([-12, -12, -10]),
                power_adjustment: crate::GainAdjustment::new(32),
                final_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(42),
            }),
        );
    }

    /// Bluetooth's graph in its parent's environment: channel six's
    /// capacitance, then for each channel its table frequency and its
    /// point at Bluetooth's tone, base 8; the reference codes are the
    /// parameters'.
    #[test]
    fn bluetooth_s_graph_writes_channel_six_s_capacitance_then_its_points() {
        let (result, record) = run(|| models(BLUETOOTH, Conversion::After(0), IDLE), BLUETOOTH);
        assert_eq!(record, PhyRecord::CLEAN);
        // The points: 32 at 40; 32 at 40, +2; 34 at 42. The first lies
        // above 0..=22: every point shifts by its distance from 10, 22.
        assert_eq!(
            result,
            Ok(PhyTxPowerOutcome {
                reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
                power_curve: crate::GainCurve::quarters([10, 12, 12]),
                point_corrections: crate::CurveCorrections::quarters([32, 32, 34]),
                power_adjustment: crate::GainAdjustment::new(78),
                final_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(42),
            })
        );
    }

    /// The analog bus that never answers stops the calibration at its first
    /// field write, recorded at the mode's own site.
    #[test]
    fn a_hung_bus_is_the_fault_at_the_mode_s_field_site() {
        for (mode, site) in [
            (PhyTxPowerMode::Wifi, WaitSite::TxPowerField),
            (BLUETOOTH, WaitSite::BluetoothTxPowerField),
        ] {
            let (result, record) = run(
                || {
                    let mut devices = models(mode, Conversion::After(0), IDLE);
                    devices.analog = AnalogMaster::new(
                        HostScript::StuckFrom(0),
                        AnalogAsWritten::behind_the_sensor_s_power_on(),
                    );
                    devices
                },
                mode,
            );
            assert_eq!(result, Err(PhyFault), "{mode:?}");
            assert_eq!(
                record.last_cause(),
                Some((site, crate::record::Cause::AnalogBus)),
                "{mode:?}"
            );
        }
    }

    /// `phy_bt_tx_gain_init`'s capacitance: channel six's, the low bank's
    /// third entry with its top two bits set, written whole; a host that
    /// never answers is the bus's fault at the field's site.
    #[test]
    fn bluetooth_s_capacitance_is_channel_six_s_byte() {
        let capacitance = |make: &dyn Fn() -> Devices| {
            same(
                make,
                |counter, hardware, record| {
                    crate::tx::power::bluetooth_tx_cap(counter, hardware, CAPACITANCE, record)
                },
                |counter, hardware| {
                    let _ended = vendor_byte(counter, hardware, 0xc2);
                },
            )
        };
        assert_eq!(
            capacitance(&|| devices(Conversion::After(0), IDLE)),
            (Ok(()), PhyRecord::CLEAN)
        );
        let (result, record) = capacitance(&|| {
            let mut models = devices(Conversion::After(0), IDLE);
            models.analog = AnalogMaster::new(
                HostScript::StuckFrom(0),
                AnalogAsWritten::behind_the_sensor_s_power_on(),
            );
            models
        });
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last_cause(),
            Some((
                WaitSite::BluetoothTxCapField,
                crate::record::Cause::AnalogBus
            ))
        );
    }

    /// Wi-Fi's environment is left on every way out; Bluetooth's graph
    /// leaves its parent's.
    #[test]
    fn wi_fi_s_environment_is_left_on_every_way_out() {
        for (ready, pbus, expected) in [
            (
                Conversion::Never,
                IDLE,
                (WaitSite::TxPower, crate::record::Cause::SarReady),
            ),
            (
                Conversion::After(0),
                PbusScript::StuckFrom(0),
                (WaitSite::TxPowerEnvironment, crate::record::Cause::Pbus),
            ),
        ] {
            let (result, record) = run(
                || models(PhyTxPowerMode::Wifi, ready, pbus),
                PhyTxPowerMode::Wifi,
            );
            assert_eq!(result, Err(PhyFault));
            assert_eq!(record.last_cause(), Some(expected));
        }
        let (result, record) = run(|| models(BLUETOOTH, Conversion::Never, IDLE), BLUETOOTH);
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxPower, crate::record::Cause::SarReady))
        );
    }
}
