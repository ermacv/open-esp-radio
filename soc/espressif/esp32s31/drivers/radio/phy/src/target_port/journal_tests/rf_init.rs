//! `phy_rf_init`'s procedure on the journal over the devices' models: its
//! calls in the vendor's order, the SAR2's branch, the results written once
//! at its end, a fault that ends it.

use oer_portable_machine_model::{Answers, AsWritten, JournalLog, compare_runs};
use oer_soc_espressif_esp32s31_hal::radio::phy::analog_i2c as hal_analog_i2c;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c as hal_i2c;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyAdcRate;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyI2cConfigurationOperation as Configuration;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::analog_i2c;
use oer_soc_espressif_esp32s31_hal::radio::phy::power_detector;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;
use oer_soc_espressif_esp32s31_hal::types::PhyBbpllCalibration;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Accumulators;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Activity;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Estimator;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::EstimatorScript;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Readiness;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Signal;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use crate::{
    PhyConfig, PhyState,
    analog::{
        crystal_duty::{FIRST_PASS, crystal_duty},
        frequency::{PhyChannelFrequencyInitRequest, channel_frequency_init},
        i2c::{
            PhyRfInitParameterSnapshot, adc_rate, configure_i2c_master_command_memory, filter_dcap,
            i2c_configuration, i2c_init1, open_i2c_xpd, rc_calibration, read_parameter_18e,
            read_sar2_initial_code, rfpll_charge_pump,
        },
        pbus::pbus_clear,
    },
    calibration::cold::ColdResults,
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    wait::{Kind, delay},
};

type Hardware<'a, 'b, A> = SensedHardware<
    'a,
    JournalPlacement<'b, A, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The SAR2's initial code the analog space answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sar2 {
    /// Zero: the SAR2 asks for its initialization.
    Zero,
    /// Not zero: the SAR2 keeps its code.
    Set,
}

/// The analog registers as written, but the SDM's sample, which reads
/// stable at once, and the SAR2's initial code, which reads as `sar2`.
struct Analog {
    written: AnalogAsWritten,
    sar2: Sar2,
}

/// The SAR2's initial code's field.
const SAR2_CODE: hal_i2c::Field =
    analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR;

impl AnalogSpace for Analog {
    fn written(&self, address: Address, byte: u8, now: oer_portable_machine_model::RunInstant) {
        self.written.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
        if address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address() {
            crate::analog::i2c::PHY_I2C_SDM_STABLE_VALUE
        } else if address == SAR2_CODE.address() && self.sar2 == Sar2::Set {
            0xff
        } else {
            self.written.answer(address, now)
        }
    }
}

type Devices = PhyDevices<AsWritten, Analog>;

/// Every wait over at its first read, the estimator ready with a signal
/// steady but for a dip at one candidate of the low pass (made up for a
/// test), the SAR2's code as `sar2` says.
fn models(sar2: Sar2) -> Devices {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            Analog {
                written: AnalogAsWritten::behind_the_sensor_s_power_on(),
                sar2,
            },
        ),
        AsWritten,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(0),
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([0, 0, 0x0080_0000]),
        // The low pass's third candidate's four samples low, every other
        // measurement steady: the two passes find different bests.
        signal: Signal::Dip {
            words: [0x0010_0000; 4],
            low: [0x0001_0000; 4],
            from: 8,
            count: 4,
        },
    });
    devices
}

/// `run` over the chip's blocks of `log`, TSENS idle (the procedure's
/// cold acquisition takes it), from a new state, which it is lent; the state after it with its answer.
fn over<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl AsyncFnOnce(
        &oer_portable_machine_model::JournalLog<A>,
        &mut Hardware<'_, '_, A>,
        &mut PhyState,
    ) -> T,
) -> (T, PhyState) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let mut state = PhyState::new(PhyConfig::production());
    let answer = with_sensed_hardware(log, memories, |hardware: &mut Hardware<'_, '_, A>| {
        super::run(run(log, hardware, &mut state))
    })
    .expect("each memory holds its block's window");
    (answer, state)
}

/// The procedure over `log`'s models: its answer and the state after it.
fn procedure<A: Answers>(log: &mut JournalLog<A>) -> (Result<(), PhyFault>, PhyState) {
    over(log, async |timer, hardware, state| {
        crate::target_port::rf_init::rf_init::<_, _>(timer, hardware, state).await
    })
}

/// The vendor's `phy_rf_init`, its calls written out in its order up to
/// the PBUS clear (SOURCE: pinned libphy `phy_rf_init`): the front end's
/// clocks and power, the BBPLL calibration, the bias registers, the analog
/// supply, 10 µs, the clear. The clear's answer.
async fn vendor_until_clear<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    const I2C: WaitSite = WaitSite::ColdI2cConfiguration;
    hardware.open_frontend_baseband_internal_clocks();
    hal_analog_i2c::enable_frontend_baseband_power(hardware);
    hal_i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Enabled);
    i2c_configuration(timer, hardware, Configuration::BiasRegisters, record, I2C)?;
    open_i2c_xpd::<_>(timer, hardware, record, WaitSite::ColdOpenI2c).await?;
    delay::<_>(
        timer,
        Kind::Settle,
        oer_portable_time_values::Duration::from_micros(10),
        record,
        WaitSite::ColdOpenI2c,
    )
    .await?;
    pbus_clear::<_>(timer, hardware, record, WaitSite::ColdPbusClear)
}

/// The vendor's `phy_rf_init` from the clear on, its calls written out in
/// its order (SOURCE: pinned libphy `phy_rf_init`, Blobray
/// `function-records`): the I2C clock, the BBPLL's I2C, the ADC rate, the
/// master's registers, the power detector, the front end, the temperature
/// sensor, the TX power background, the RC calibration and its DCAP, the
/// charge pump's byte, the first I2C stage, the charge pump, the command
/// memory, the SAR2's code and its initialization when zero, the front
/// end's update, the crystal duty, the channel frequency. The results the
/// vendor keeps: the parameters and the three duties.
async fn vendor_from_clear<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    record: &mut PhyRecord,
) -> Result<ColdResults, PhyFault> {
    const I2C: WaitSite = WaitSite::ColdI2cConfiguration;
    hal_i2c::configure_clock_selection(hardware);
    i2c_configuration(
        timer,
        hardware,
        Configuration::EnableBbpllCalibration,
        record,
        I2C,
    )?;
    adc_rate(timer, hardware, PhyAdcRate::High, record, I2C)?;
    hal_i2c::configure_master_registers(hardware);
    power_detector::initialize_registers(hardware);
    crate::hardware::configure_phy_front_end_registers(hardware);
    power_detector::configure_background(hardware);
    i2c_configuration(
        timer,
        hardware,
        Configuration::RcCalibrationSettings,
        record,
        I2C,
    )?;
    let rc = rc_calibration::<_>(timer, hardware, record, WaitSite::ColdRcCalibration).await?;
    filter_dcap(timer, hardware, rc.filter_dcap(), record, I2C)?;
    let parameter =
        PhyRfInitParameterSnapshot::new(rc, read_parameter_18e(timer, hardware, record, I2C)?);
    i2c_init1(timer, hardware, parameter, record, I2C)?;
    let pump = rfpll_charge_pump::<_>(timer, hardware, record, WaitSite::ColdChargePump)?;
    let parameter = parameter.with_parameter_18e(pump.parameter_18e);
    configure_i2c_master_command_memory(hardware, parameter);
    if read_sar2_initial_code(timer, hardware, record, I2C)? == 0 {
        i2c_configuration(
            timer,
            hardware,
            Configuration::Sar2Initialization,
            record,
            I2C,
        )?;
    }
    crate::hardware::configure_phy_front_end_update(hardware);
    let duty = crystal_duty::<_>(timer, hardware, FIRST_PASS, record, WaitSite::CrystalDuty)?;
    channel_frequency_init::<_>(
        timer,
        hardware,
        PhyChannelFrequencyInitRequest {
            middle_xtal_duty: duty.low_frequency.best_candidate,
            outer_xtal_duty: duty.high_frequency.best_candidate,
        },
        record,
    )?;
    Ok(ColdResults::new(
        parameter,
        [
            duty.initial_duty,
            duty.low_frequency.best_candidate,
            duty.high_frequency.best_candidate,
        ],
    ))
}

/// The vendor's results over `sar2`'s models: what it kept.
fn vendor_results(sar2: Sar2) -> ColdResults {
    let mut log = JournalLog::new(models(sar2));
    let (results, _) = over(&mut log, async |timer, hardware, _state| {
        let mut record = PhyRecord::CLEAN;
        vendor_until_clear(timer, hardware, &mut record).await?;
        vendor_from_clear(timer, hardware, &mut record).await
    });
    results.expect("the vendor's run ends")
}

/// The procedure's journal is the vendor's order on either SAR2 code and
/// ends at the vendor's time, its waits the vendor's; it ends done, and it
/// writes its results whole into the state's place: the parameters, then
/// the initial duty, the low pass's and the high pass's bests, as the
/// vendor keeps them.
#[test]
fn the_procedure_is_the_vendor_s_order_and_writes_its_results_at_its_end() {
    for sar2 in [Sar2::Zero, Sar2::Set] {
        let ours = core::cell::Cell::new(None);
        let vendor = core::cell::Cell::new(None);
        let difference = compare_runs(
            || models(sar2),
            |log| {
                let (answer, state) = procedure(log);
                ours.set(Some(log.time().now()));
                assert_eq!(answer, Ok(()), "{sar2:?}");
                let expected = vendor_results(sar2);
                assert_eq!(
                    state.rf_init_parameter_snapshot(),
                    expected.parameter(),
                    "{sar2:?}"
                );
                assert_eq!(
                    state
                        .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
                        .common
                        .xtal_duty,
                    expected.xtal_duty(),
                    "{sar2:?}"
                );
                // The two passes' bests differ, so an exchange of the
                // middle and the outer duty shows.
                let [_, middle, outer] = expected.xtal_duty();
                assert_ne!(middle, outer, "{sar2:?}");
            },
            |log| {
                let (answer, _) = over(log, async |timer, hardware, _state| {
                    let mut record = PhyRecord::CLEAN;
                    vendor_until_clear(timer, hardware, &mut record).await?;
                    vendor_from_clear(timer, hardware, &mut record).await
                });
                assert!(answer.is_ok(), "{sar2:?}");
                vendor.set(Some(log.time().now()));
            },
        );
        assert_eq!(difference, None, "{sar2:?}");
        assert_eq!(ours.get(), vendor.get(), "{sar2:?}: the end's time");
    }
}

/// The SAR2's initialization runs on a zero code alone: the two codes'
/// journals part, and the zero's is the longer.
#[test]
fn the_sar2_is_initialized_on_a_zero_code_alone() {
    let length = |sar2| {
        let mut log = JournalLog::new(models(sar2));
        let (answer, _) = procedure(&mut log);
        assert_eq!(answer, Ok(()));
        log.accesses().len()
    };
    assert!(length(Sar2::Zero) > length(Sar2::Set));
}

/// A force test of the clear that never ends ends the procedure at the
/// clear: its fault, the record's site, nothing after it on the journal,
/// and the results' place as the registration made it.
#[test]
fn a_fault_ends_the_procedure_and_leaves_the_results_unmeasured() {
    let stuck = || {
        let mut devices = models(Sar2::Zero);
        devices.fe.pbus = oer_soc_espressif_esp32s31_testing_models::phy::pbus::Pbus::new(
            PbusScript::Idle(HostIdle::NeverAfterCommand),
        );
        devices
    };
    let difference = compare_runs(
        stuck,
        |log| {
            let (answer, state) = procedure(log);
            assert_eq!(answer, Err(PhyFault));
            assert_eq!(
                state.record().last_cause(),
                Some((WaitSite::ColdPbusClear, crate::record::Cause::Pbus))
            );
            let unmeasured = ColdResults::UNMEASURED;
            assert_eq!(state.rf_init_parameter_snapshot(), unmeasured.parameter());
            assert_eq!(
                state
                    .calibration_snapshot(crate::channel::REGISTRATION_CHANNEL)
                    .common
                    .xtal_duty,
                unmeasured.xtal_duty()
            );
        },
        |log| {
            let (answer, _) = over(log, async |timer, hardware, _state| {
                let mut record = PhyRecord::CLEAN;
                vendor_until_clear(timer, hardware, &mut record).await
            });
            assert_eq!(answer, Err(PhyFault));
        },
    );
    assert_eq!(difference, None);
}
