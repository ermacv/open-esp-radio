//! The power control point and the TX power over the models, each against
//! the vendor's order written out on a journal of its own; the outcomes
//! and the records against the vendor's arithmetic.

use super::*;
use crate::record::ExhaustedWait;
use oer_chips_esp32s31_hal::peripherals::analog_bus::model::{
    AnalogAsWritten, AnalogMaster, HostScript,
};

/// A SAR sample two of whose measurements a point averages to `level` with
/// [`REFERENCE_CODES`] and an offset of 3: `phy_rfcal_pwrctrl`'s average of
/// two `phy_tx_power_db` values, read back.
fn sample_of_level(level: i16) -> u16 {
    (0..0x2000)
        .find(|&sample| {
            let db = crate::tx::calibration::phy_tx_power_db(sample, REFERENCE_CODES, 3);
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

    fn request(base: i16, serial: i16, clear: bool) -> PhyPowerControlPointRequest {
        PhyPowerControlPointRequest {
            identity: 1,
            target: TARGET,
            tone_selector: 0x80,
            base_attenuation: base,
            initial_serial_error: serial,
            power_offset: 3,
            reference_codes: REFERENCE_CODES,
            clear_tone_after_ready: clear,
        }
    }

    /// The point over iterations whose errors are `errors`, the last
    /// repeated, against the vendor's iterations at `tones`, with the arm
    /// kept and cleared: its outcome, the same either way.
    fn point(
        base: i16,
        serial: i16,
        errors: &[i16],
        tones: &[u8],
    ) -> Result<PhyPowerControlPointOutcome, PhyFault> {
        // Each iteration: two measurements of two conversions.
        let samples: std::vec::Vec<u16> = errors
            .iter()
            .flat_map(|&error| [sample_of_level(TARGET + error); 4])
            .collect();
        let samples = Samples::Listed(samples.leak());
        let [kept, cleared] = [false, true].map(|clear| {
            let (result, record) = same(
                || sampled(Conversion::After(0), samples, IDLE),
                |counter, hardware, record| {
                    crate::tx::power::power_control_point::<RomShortDelay, _>(
                        counter,
                        hardware,
                        request(base, serial, clear),
                        record,
                        WaitSite::TxPower,
                    )
                },
                |counter, hardware| {
                    assert!(vendor_point(counter, hardware, 0x80, tones, clear));
                },
            );
            assert_eq!(record, PhyRecord::Clean);
            result
        });
        assert_eq!(kept, cleared);
        kept
    }

    fn ended(
        base: i16,
        attenuation: u8,
        iterations: u8,
    ) -> Result<PhyPowerControlPointOutcome, PhyFault> {
        Ok(PhyPowerControlPointOutcome {
            identity: 1,
            correction: i8::try_from((i16::from(attenuation) - base).max(-24))
                .expect("a correction"),
            attenuation,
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

    /// The serial error is ROM's i16: a base of 100 and a serial error of
    /// 130 ask for 100, held, not a wrapped byte.
    #[test]
    fn the_serial_error_is_sixteen_bits_wide() {
        assert_eq!(point(100, 130, &[0], &[100, 100]), ended(100, 100, 2));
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
                crate::tx::power::power_control_point::<RomShortDelay, _>(
                    counter,
                    hardware,
                    request(20, 4, true),
                    record,
                    WaitSite::TxPower,
                )
            },
            |counter, hardware| {
                assert!(!vendor_point(counter, hardware, 0x80, &[24], true));
            },
        );
        assert_eq!(result, Err(PhyFault::SarReady));
        assert_eq!(record.count(), 1);
    }
}

mod tx_power {
    use super::*;
    use crate::tx::power::{PhyTxPowerMode, PhyTxPowerOutcome, PhyTxPowerParameters};

    const CAPACITANCE: [u8; 6] = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15];
    const BLUETOOTH: PhyTxPowerMode = PhyTxPowerMode::Bluetooth {
        tone_selector: 0x40,
    };

    fn parameters(already_calibrated: bool, clear: bool) -> PhyTxPowerParameters {
        PhyTxPowerParameters {
            already_calibrated,
            crystal_selector: 0,
            environment: ENVIRONMENT,
            capacitance: CAPACITANCE,
            target_adjustment: 4,
            power_offset: 3,
            initial_attenuation: 40,
            clear_tone_after_ready: clear,
            reference_codes: REFERENCE_CODES,
        }
    }

    /// The models of a run in `mode`: every point's measurement at its
    /// target (52); in Wi-Fi's graph the reference codes' eight
    /// conversions before them, measured at [`REFERENCE_CODES`].
    fn models(mode: PhyTxPowerMode, ready: Conversion, pbus: PbusScript) -> Devices {
        let level = sample_of_level(52);
        let samples: std::vec::Vec<u16> = match mode {
            PhyTxPowerMode::Wifi => REFERENCE_CODES
                .iter()
                .flat_map(|&code| [u16::try_from(code).expect("a code"); 4])
                .chain([level])
                .collect(),
            PhyTxPowerMode::Bluetooth { .. } => std::vec![level],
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
        counter: &runs::Marking<'_, A>,
        hardware: &mut Marked<'_, '_, A>,
        mode: PhyTxPowerMode,
        clear: bool,
        attenuations: [u8; 3],
    ) {
        let graph = |counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>| {
            let mut record = PhyRecord::Clean;
            let selector = match mode {
                PhyTxPowerMode::Wifi => 0x80,
                PhyTxPowerMode::Bluetooth { .. } => {
                    if !vendor_byte(counter, hardware, 0xd2) {
                        return;
                    }
                    0x40
                }
            };
            for ((code, byte), attenuation) in [(1, 0xd0), (6, 0xd2), (11, 0xd4)]
                .into_iter()
                .zip(attenuations)
            {
                if crate::analog::rfpll::set_table_frequency::<RomShortDelay, _>(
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
                    if code == 1
                        && !vendor_reference_codes(
                            counter,
                            hardware,
                            crate::tx::sar::ReadyPoll::Tone,
                            clear,
                        )
                    {
                        return;
                    }
                }
                if !vendor_point(
                    counter,
                    hardware,
                    selector,
                    &[attenuation, attenuation],
                    true,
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
                vendor_exit(counter, hardware, ENVIRONMENT);
            }
            PhyTxPowerMode::Bluetooth { .. } => graph(counter, hardware),
        }
    }

    /// The TX power in `mode` over `make` against the vendor's: its result
    /// and its record.
    fn run(
        make: impl Fn() -> Devices,
        mode: PhyTxPowerMode,
        already: bool,
        clear: bool,
    ) -> (Result<PhyTxPowerOutcome, PhyFault>, PhyRecord) {
        same(
            make,
            |counter, hardware, record| {
                crate::tx::power::tx_power::<RomShortDelay, _>(
                    counter,
                    hardware,
                    parameters(already, clear),
                    mode,
                    record,
                    WaitSite::TxPower,
                )
            },
            |counter, hardware| {
                if !already {
                    vendor_tx_power(counter, hardware, mode, clear, [40, 40, 42]);
                }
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
                false,
                true,
            );
            assert_eq!(result, Err(PhyFault::FrequencyReady), "{mode:?}");
            assert_eq!(
                record.last(),
                Some(ExhaustedWait {
                    site: WaitSite::TxPowerFrequency,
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
    /// each with their controls 0, 0x5555, then 0xaaaa; then the point.
    #[test]
    fn wi_fi_s_graph_visits_its_three_channels_in_the_environment() {
        for clear in [false, true] {
            let (result, record) = run(
                || models(PhyTxPowerMode::Wifi, Conversion::After(0), IDLE),
                PhyTxPowerMode::Wifi,
                false,
                clear,
            );
            assert_eq!(record, PhyRecord::Clean);
            // The points: -12 at 40; -12 at 40, +2 on the second; -10 at 42.
            // The first lies below 0..=16: every point shifts by its
            // distance from 12, -24.
            assert_eq!(
                result,
                Ok(PhyTxPowerOutcome {
                    reference_codes: REFERENCE_CODES,
                    power_curve: [12, 14, 14],
                    point_corrections: [-12, -12, -10],
                    power_adjustment: 28,
                    final_attenuation: 42,
                    current_channel: 11,
                    calibration_performed: true,
                }),
                "{clear}"
            );
        }
    }

    /// Bluetooth's graph in its parent's environment: channel six's
    /// capacitance, then for each channel its table frequency and its
    /// point at Bluetooth's tone, base 8; the reference codes are the
    /// parameters'.
    #[test]
    fn bluetooth_s_graph_writes_channel_six_s_capacitance_then_its_points() {
        let (result, record) = run(
            || models(BLUETOOTH, Conversion::After(0), IDLE),
            BLUETOOTH,
            false,
            true,
        );
        assert_eq!(record, PhyRecord::Clean);
        // The points: 32 at 40; 32 at 40, +2; 34 at 42. The first lies
        // above 0..=22: every point shifts by its distance from 10, 22.
        assert_eq!(
            result,
            Ok(PhyTxPowerOutcome {
                reference_codes: REFERENCE_CODES,
                power_curve: [10, 12, 12],
                point_corrections: [32, 32, 34],
                power_adjustment: 74,
                final_attenuation: 42,
                current_channel: 0,
                calibration_performed: true,
            })
        );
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
                    let _ended = vendor_byte(counter, hardware, 0xd2);
                },
            )
        };
        assert_eq!(
            capacitance(&|| devices(Conversion::After(0), IDLE)),
            (Ok(()), PhyRecord::Clean)
        );
        let (result, record) = capacitance(&|| {
            let mut models = devices(Conversion::After(0), IDLE);
            models.analog = AnalogMaster::new(HostScript::StuckFrom(0), AnalogAsWritten::new(0));
            models
        });
        assert_eq!(result, Err(PhyFault::AnalogBus));
        assert_eq!(
            record.last().map(|wait| wait.site),
            Some(WaitSite::TxCalibrationField)
        );
    }

    /// Calibrated already: no access, the parameters' codes and attenuation.
    #[test]
    fn calibrated_already_makes_no_access() {
        for mode in [PhyTxPowerMode::Wifi, BLUETOOTH] {
            let (result, _) = run(
                || models(mode, Conversion::After(0), IDLE),
                mode,
                true,
                true,
            );
            assert_eq!(
                result,
                Ok(PhyTxPowerOutcome {
                    reference_codes: REFERENCE_CODES,
                    power_curve: [0; 3],
                    point_corrections: [0; 3],
                    power_adjustment: 0,
                    final_attenuation: 40,
                    current_channel: 0,
                    calibration_performed: false,
                })
            );
        }
    }

    /// Wi-Fi's environment is left on every way out; Bluetooth's graph
    /// leaves its parent's.
    #[test]
    fn wi_fi_s_environment_is_left_on_every_way_out() {
        for (ready, pbus, fault) in [
            (Conversion::Never, IDLE, PhyFault::SarReady),
            (
                Conversion::After(0),
                PbusScript::StuckFrom(0),
                PhyFault::Pbus,
            ),
        ] {
            let (result, _) = run(
                || models(PhyTxPowerMode::Wifi, ready, pbus),
                PhyTxPowerMode::Wifi,
                false,
                true,
            );
            assert_eq!(result, Err(fault));
        }
        let (result, _) = run(
            || models(BLUETOOTH, Conversion::Never, IDLE),
            BLUETOOTH,
            false,
            true,
        );
        assert_eq!(result, Err(PhyFault::SarReady));
    }
}
