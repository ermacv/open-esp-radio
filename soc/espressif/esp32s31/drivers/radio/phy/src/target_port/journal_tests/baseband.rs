//! The baseband's program on the journal over the devices' models: its
//! scopes' take-downs on every way out.

use oer_ip_espressif_fe_model::estimator::Accumulators;
use oer_ip_espressif_fe_model::estimator::Activity;
use oer_ip_espressif_fe_model::estimator::Estimator;
use oer_ip_espressif_fe_model::estimator::EstimatorScript;
use oer_ip_espressif_fe_model::estimator::Readiness;
use oer_ip_espressif_fe_model::estimator::Signal;
use oer_ip_espressif_fe_model::frequency::FrequencyReadiness;
use oer_ip_espressif_fe_model::frequency::FrequencySynthesizer;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_fe_model::power_detector::Conversion;
use oer_ip_espressif_fe_model::power_detector::Samples;
use oer_ip_espressif_fe_model::power_detector::Sar;
use oer_ip_espressif_fe_model::power_detector::SarScript;
use oer_ip_espressif_fe_model::transmit_dc_offset::Comparator;
use oer_ip_espressif_fe_model::transmit_dc_offset::Measurement;
use oer_ip_espressif_fe_model::transmit_dc_offset::TxDcMeasurement;
use oer_ip_espressif_fe_model::transmit_dc_offset::TxDcScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Answers, AsWritten, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use crate::{
    PhyConfig, PhyState,
    target_port::{NoopPhyObserver, PhyFault},
};

use crate::target_port::baseband::{channel, receive};

type Hardware<'a, 'b, A> = SensedHardware<
    'a,
    JournalPlacement<'b, A, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The models of a whole baseband: every wait over at its first read, the
/// SAR's sample moving, the TX DC's comparators cycling, the estimator
/// ready with a steady signal (made up for a test).
fn models() -> PhyDevices<AsWritten> {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(0),
        samples: Samples::Cycling {
            base: 0x0f0,
            step: 37,
            period: 211,
        },
    });
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
        ready: Measurement::After(0),
        i: Comparator::Cycling {
            every: 3,
            from: 0,
            until: 1,
        },
        q: Comparator::Cycling {
            every: 5,
            from: 0,
            until: 2,
        },
    });
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(0),
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([0, 0, 0x0080_0000]),
        signal: Signal::Constant([0x10, 0x10, 0x10, 0x10]),
    });
    devices
}

/// The program over the chip's blocks of `log`, TSENS acquired, from a new
/// state: its answer.
fn program<A: Answers>(log: &mut JournalLog<A>) -> Result<(), PhyFault> {
    program_recorded(log).0
}

/// The program over the chip's blocks of `log`, TSENS acquired, from a new
/// state: its answer and its record.
fn program_recorded<A: Answers>(
    log: &mut JournalLog<A>,
) -> (Result<(), PhyFault>, crate::record::PhyRecord) {
    let mut state = PhyState::new(PhyConfig::production());
    let answer = program_on(log, &mut state);
    (answer, *state.record())
}

/// The program over the chip's blocks of `log`, TSENS acquired, over
/// `state`: its answer.
fn program_on<A: Answers>(log: &mut JournalLog<A>, state: &mut PhyState) -> Result<(), PhyFault> {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    with_sensed_hardware(log, memories, |hardware: &mut Hardware<'_, '_, A>| {
        crate::target_port::baseband::baseband::<_, _, _>(
            log,
            hardware,
            &mut NoopPhyObserver,
            state,
            crate::channel::REGISTRATION_CHANNEL,
        )
    })
    .expect("each memory holds its block's window")
}

/// The program's steps in the vendor's order, written out: the
/// calibration clock, the calibration mode, the gain's enable, the TX
/// side, the gain's disable after PBUS memory, the receive side, the AGC's
/// enable, the channel, the idle mode, the I2C TX rate and the TX power
/// tracking (SOURCE: libphy `phy_bb_init`).
fn vendor_order<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), PhyFault> {
    use oer_ip_espressif_fe_block::registers::{
        frequency_parameter_1_status::BasebandMode,
        table_memory_index_source::ForceDigitalGainEnable as PhyForcedDigitalGain,
    };
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
        .enable_calibration_clock();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .set_baseband_mode(BasebandMode::Calibration);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
        .configure_forced_digital_gain(
            PhyForcedDigitalGain::Enabled,
            oer_ip_espressif_fe_block::clocks::DigitalGain::new(-120),
        );
    vendor_transmit(timer, hardware, state)?;
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
        .configure_forced_digital_gain(
            PhyForcedDigitalGain::Disabled,
            oer_ip_espressif_fe_block::clocks::DigitalGain::new(-120),
        );
    vendor_receive(timer, hardware, state)?;
    crate::hardware::enable_phy_agc(hardware);
    channel::<_, _, _>(
        timer,
        hardware,
        &mut NoopPhyObserver,
        state,
        crate::channel::REGISTRATION_CHANNEL,
    )?;
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .set_baseband_mode(BasebandMode::Idle);
    crate::hardware::configure_phy_i2c_tx_rate(hardware);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(hardware)
        .configure_tx_power_tracking(
        oer_ip_espressif_wifi_bb_block::registers::tx_power_track_control_0::TrackEnable::Enabled,
    );
    Ok(())
}

/// The steps under the forced gain, each a procedure with a test of its own: the TX chain, TX CFR,
/// the Bluetooth step, PBUS memory (SOURCE: libphy `phy_bb_init`).
fn vendor_transmit<A: Answers>(
    timer: &JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), PhyFault> {
    let (results, record) = state.tx_results_and_record();
    let _done = crate::target_port::calibration::tx_chain::<_>(timer, hardware, results, record)?;
    state.apply_tx_chain_temperature();
    crate::calibration::baseband::tx_cfr(hardware);
    vendor_bluetooth_step(timer, hardware, state)?;
    crate::analog::pbus::memory::pbus_memory(hardware);
    Ok(())
}

/// The Bluetooth TX gain's step: the frequency 0x985 from the table, the TX capacitance, the TX DC
/// of the three rows, the TX power, the TX DC through the power detector, the gain image and its
/// publication inside the registration's force-TX/RX pair (SOURCE: libphy `phy_bt_tx_gain_init`).
fn vendor_bluetooth_step<A: Answers>(
    timer: &JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), PhyFault> {
    use crate::{
        calibration::bluetooth::{BluetoothTxGainRequest, calculate_bluetooth_tx_gain},
        record::WaitSite,
        tx::{
            calibration::PhyTxCalibrationParameters,
            dc_offset::{PhyTxDcMode, TxDc, tx_dc},
            dc_power_detector::PhyTxDcPwdetMode,
            power::{PhyTxPowerParameters, bluetooth_tx_cap},
        },
    };
    let written = state
        .rf_init_parameter_snapshot()
        .filter_dcap()
        .auxiliary_32;
    let (tx, record) = state.tx_results_and_record();
    let capacitance = tx.capacitance().capacitance;
    crate::analog::rfpll::set_table_frequency::<_>(
        timer,
        hardware,
        crate::analog::rfpll::table_frequency!(0x985),
        record,
        WaitSite::BluetoothTxGainFrequency,
    )?;
    bluetooth_tx_cap(timer, hardware, capacitance, record)?;
    let mut offsets = TxDc::UNMEASURED;
    let rows = tx_dc::<_>(
        timer,
        hardware,
        PhyTxDcMode::Bluetooth,
        &mut offsets,
        record,
        WaitSite::BluetoothTxDcOffset,
    )?
    .place()
    .power_detector_rows();
    let power = crate::target_port::bluetooth::bluetooth_tx_power::<_, _>(
        timer,
        hardware,
        record,
        PhyTxPowerParameters {
            environment: PhyTxCalibrationParameters {
                dco: tx.dc().first_row(),
            },
            capacitance,
            initial_attenuation: tx.power().final_attenuation,
            reference_codes: tx.power().reference_codes,
        },
        written,
        rows[0],
    )?;
    let mut searched = TxDc::with_power_detector_rows(rows);
    crate::target_port::calibration::tx_dc_pwdet::<_, _>(
        timer,
        hardware,
        &mut searched,
        PhyTxDcPwdetMode::Bluetooth,
        &mut crate::tx::sar::Unwatched,
        record,
    )?;
    let image = crate::tx::gain::Image {
        seed: searched.power_detector_rows(),
        gains: calculate_bluetooth_tx_gain(BluetoothTxGainRequest {
            curve: power.power_curve,
            adjustment: power.power_adjustment,
            base: crate::tx::gain::GainBase::ZERO,
        }),
        config: tx.iq().correction,
    };
    crate::target_port::bluetooth::publish_gain::<_, _>(
        timer,
        hardware,
        &image,
        crate::analog::pbus::ForceTxRxDepth::Outermost.nested(),
    );
    Ok(())
}

/// The steps between the forced gain and the AGC's enable: the second temperature, RX IQ, the RX
/// table, the saturation's bit 26 and its reset off, the saturation check, the RX gain, the reset
/// on, the register init over the generated tables' last indices, 71 and 75, the AGC's update and
/// its last two words (SOURCE: libphy `phy_bb_init`).
fn vendor_receive<A: Answers>(
    timer: &JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), PhyFault> {
    use crate::{
        calibration::baseband::{PhyRegisterInitParameters, PhyRxTableInitParameters},
        record::WaitSite,
    };
    let temperature = crate::analog::temperature::temperature(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::BasebandTemperatureSecond,
    )?;
    state.apply_temperature_outcome(temperature);
    let parameters = state.rx_iq_parameters();
    let coefficient =
        crate::rx::iq::rx_iq_init::<_, _>(timer, hardware, &parameters, state.record_mut())?;
    state.apply_rx_iq_outcome(coefficient);
    crate::hardware::configure_phy_rx_table(
        hardware,
        PhyRxTableInitParameters {
            wifi: crate::calibration::baseband::TableLimit::constant::<79>(),
        },
    );
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).set_saturation_bit_26();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).disable_rf_rx_saturation();
    let saturation = crate::rx::saturation::rx_saturation::<_>(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::RxSaturation,
    )?;
    state.apply_rx_saturation(saturation);
    let parameters = state.rx_gain_init_parameters();
    let (tables, record) = state.rx_gain_tables_and_record();
    crate::rx::gain::rx_gain::<_, _>(timer, hardware, parameters, tables, record)?;
    state.commit_rx_gain_tables();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).enable_rf_rx_saturation();
    crate::hardware::configure_phy_registers(
        hardware,
        PhyRegisterInitParameters {
            wifi: crate::calibration::baseband::TableLimit::constant::<71>(),
            shared: crate::calibration::baseband::TableLimit::constant::<75>(),
        },
    );
    crate::hardware::configure_phy_bb_agc_register_update(hardware);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).update_post_initialization();
    Ok(())
}

/// `run` over the chip's blocks of `log`, TSENS acquired, from a new
/// state.
fn over<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl AsyncFnOnce(
        &oer_portable_machine_model::JournalLog<A>,
        &mut Hardware<'_, '_, A>,
        &mut PhyState,
    ) -> T,
) -> T {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let mut state = PhyState::new(PhyConfig::production());
    with_sensed_hardware(log, memories, |hardware: &mut Hardware<'_, '_, A>| {
        super::run(run(log, hardware, &mut state))
    })
    .expect("each memory holds its block's window")
}

#[test]
fn the_success_trace_is_the_vendor_s() {
    let difference = oer_portable_machine_model::compare_runs(
        models,
        |log| assert_eq!(program(log), Ok(())),
        |log| {
            let answer = over(log, async |timer, hardware, state| {
                vendor_order(timer, hardware, state)
            });
            assert!(answer.is_ok());
        },
    );
    assert_eq!(difference, None);
}

/// Where an access went, and which way.
type Place = (
    oer_portable_machine_model::Region,
    usize,
    oer_portable_machine_model::Direction,
);

/// The places of `writes`' accesses on a journal of its own.
fn places_of<A: Answers>(
    make: impl FnOnce() -> A,
    writes: impl FnOnce(&JournalLog<A>, &mut Hardware<'_, '_, A>),
) -> std::vec::Vec<Place> {
    let mut log = JournalLog::new(make());
    let memories = RadioMemories::new(&mut log, 0);
    with_sensed_hardware(&log, memories, |hardware| writes(&log, hardware))
        .expect("each memory holds its block's window");
    log.accesses()
        .iter()
        .map(|access| {
            (
                access.region,
                usize::try_from(access.offset.get()).unwrap(),
                access.direction,
            )
        })
        .collect()
}

/// The forced gain's take-down's places.
fn gain_disable() -> std::vec::Vec<Place> {
    places_of(models, |_, hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware).configure_forced_digital_gain(oer_ip_espressif_fe_block::registers::table_memory_index_source::ForceDigitalGainEnable::Disabled, oer_ip_espressif_fe_block::clocks::DigitalGain::new(-120))
    })
}

/// The calibration mode's take-down's places.
fn idle() -> std::vec::Vec<Place> {
    places_of(models, |_, hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware).set_baseband_mode(
            oer_ip_espressif_fe_block::registers::frequency_parameter_1_status::BasebandMode::Idle,
        )
    })
}

/// The AGC's enable's places.
fn agc_enable() -> std::vec::Vec<Place> {
    places_of(models, |_, hardware| {
        crate::hardware::enable_phy_agc(hardware)
    })
}

/// The program over `make`'s models: its answer and the places of its
/// accesses.
fn failed(
    make: impl Fn() -> PhyDevices<AsWritten>,
) -> (
    Result<(), crate::fault::PhyFault>,
    std::vec::Vec<Place>,
    crate::record::PhyRecord,
) {
    let mut log = JournalLog::new(make());
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let mut state = PhyState::new(PhyConfig::production());
    let answer = with_sensed_hardware(log, memories, |hardware: &mut Hardware<'_, '_, _>| {
        crate::target_port::baseband::baseband::<_, _, _>(
            log,
            hardware,
            &mut NoopPhyObserver,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        )
    })
    .expect("each memory holds its block's window");
    let record = *state.record();
    let accesses = log.accesses();
    // Both levels are down by their values, whichever of them the fault was inside of.
    super::state::leaves(log, || {
        with_sensed_hardware(log, memories, |hardware: &mut Hardware<'_, '_, _>| {
            use oer_ip_espressif_fe_block::registers::{
                frequency_parameter_1_status::BasebandMode,
                table_memory_index_source::ForceDigitalGainEnable as PhyForcedDigitalGain,
            };

            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
                .configure_forced_digital_gain(
                    PhyForcedDigitalGain::Disabled,
                    oer_ip_espressif_fe_block::clocks::DigitalGain::new(-120),
                );
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
                .set_baseband_mode(BasebandMode::Idle);
        })
        .expect("each memory holds its block's window")
    });
    let places = accesses
        .iter()
        .map(|access| {
            (
                access.region,
                usize::try_from(access.offset.get()).unwrap(),
                access.direction,
            )
        })
        .collect();
    (answer, places, record)
}

/// `places` ends with `tail`.
fn ends_with(places: &[Place], tail: &[Place]) -> bool {
    places.len() >= tail.len() && places[places.len() - tail.len()..] == *tail
}

/// A fault inside the gain's scope (the TX DC's conversion never ready)
/// ends the program with the gain's disable, then the idle mode: the two
/// scopes open, taken down in the reverse of their set-up. No AGC enable
/// follows (the vendor's failure path writes one; the RF's close disables
/// it again, see the program's DEPARTURE).
#[test]
fn a_fault_inside_the_gain_s_scope_takes_down_both_scopes() {
    let (answer, places, record) = failed(|| {
        let mut devices = models();
        devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
            ready: Measurement::Never,
            i: Comparator::Cycling {
                every: 3,
                from: 0,
                until: 1,
            },
            q: Comparator::Cycling {
                every: 5,
                from: 0,
                until: 2,
            },
        });
        devices
    });
    assert_eq!(answer, Err(crate::fault::PhyFault));
    assert_eq!(
        record.last_cause(),
        Some((
            crate::record::WaitSite::TxDcOffset,
            crate::record::Cause::TxDcReady
        ))
    );
    let tail = [gain_disable(), idle()].concat();
    assert!(ends_with(&places, &tail));
    let agc = agc_enable();
    assert!(
        !places
            .windows(agc.len())
            .any(|window| window == agc.as_slice())
    );
}

/// A fault after the gain's scope ended and before the channel (RX IQ's
/// estimator never ready) ends the program with the idle mode alone: the
/// gain's disable is not written again.
#[test]
fn a_fault_after_the_gain_s_scope_takes_down_the_calibration_mode_alone() {
    let (answer, places, record) = failed(|| {
        let mut devices = models();
        devices.fe.estimator = Estimator::new(EstimatorScript {
            ready: Readiness::Never,
            activity: Activity::First(0),
            accumulators: Accumulators::Constant([0, 0, 0x0080_0000]),
            signal: Signal::Constant([0x10, 0x10, 0x10, 0x10]),
        });
        devices
    });
    assert_eq!(answer, Err(crate::fault::PhyFault));
    assert_eq!(
        record.last_cause(),
        Some((
            crate::record::WaitSite::RxDcOffset,
            crate::record::Cause::EstimatorReady
        ))
    );
    let gain = gain_disable();
    let tail = [gain.clone(), idle()].concat();
    assert!(ends_with(&places, &idle()));
    assert!(!ends_with(&places, &tail));
}

/// The models with the synthesizer ready for the first `switches` channel
/// switches and never after.
fn stuck_after(switches: usize) -> PhyDevices<AsWritten> {
    let mut devices = models();
    devices.fe.frequency =
        FrequencySynthesizer::with_readiness(0, FrequencyReadiness::StuckFrom(switches));
    devices
}

/// The models whose synthesizer is never ready again from the channel's
/// switch on: the fewest switches ready at once for which the program
/// reaches the channel and fails in it (the earlier procedures switch the
/// frequency too).
fn stuck_in_the_channel() -> PhyDevices<AsWritten> {
    let switches = (0..256)
        .find(|switches| {
            let mut log = JournalLog::new(stuck_after(*switches));
            let (answer, record) = program_recorded(&mut log);
            matches!(answer, Err(crate::fault::PhyFault)) && in_the_channel(&record)
        })
        .expect("the channel switches the frequency after the procedures");
    stuck_after(switches)
}

/// The record's last wait is the channel step's: its frequency never ready.
fn in_the_channel(record: &crate::record::PhyRecord) -> bool {
    record.last_cause()
        == Some((
            crate::record::WaitSite::ChannelFrequency,
            crate::record::Cause::FrequencyReady,
        ))
}

/// A fault in the channel ends the program with the idle mode alone.
#[test]
fn a_fault_in_the_channel_takes_down_the_calibration_mode_alone() {
    let (answer, places, record) = failed(stuck_in_the_channel);
    assert_eq!(answer, Err(crate::fault::PhyFault));
    assert!(in_the_channel(&record), "{record:?}");
    assert!(ends_with(&places, &idle()));
    assert!(!ends_with(&places, &[gain_disable(), idle()].concat()));
}

/// A failed registration drops the PHY's core: after the program's
/// take-downs its destructor's take-down of the PHY's registers runs, the
/// RF's close with the AGC's disable among its edges, TSENS released, the
/// PHY's own fields off (`owner::take_down_phy_registers`, the registers'
/// part of `take_down_hardware`; its clocks are the domain's, outside the
/// journal).
#[test]
fn the_core_s_take_down_follows_the_program_s() {
    let make = stuck_in_the_channel;
    let mut log = JournalLog::new(make());
    let memories = RadioMemories::new(&mut log, 0);
    let mut state = PhyState::new(PhyConfig::production());
    let answer = with_sensed_hardware(&log, memories, |hardware: &mut Hardware<'_, '_, _>| {
        let answer = crate::target_port::baseband::baseband::<_, _, _>(
            &log,
            hardware,
            &mut NoopPhyObserver,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        );
        crate::target_port::owner::take_down_phy_registers::<_>(&log, hardware);
        answer
    })
    .expect("each memory holds its block's window");
    assert_eq!(answer, Err(crate::fault::PhyFault));
    assert!(in_the_channel(state.record()), "{:?}", state.record());
    let places: std::vec::Vec<Place> = log
        .accesses()
        .iter()
        .map(|access| {
            (
                access.region,
                usize::try_from(access.offset.get()).unwrap(),
                access.direction,
            )
        })
        .collect();
    let take_down = places_of(make, |log, hardware| {
        crate::target_port::owner::take_down_phy_registers::<_>(log, hardware);
    });
    let tail = [idle(), take_down].concat();
    assert!(ends_with(&places, &tail));
}

/// The program writes each of its results into the state: RX IQ's
/// coefficient, the saturation's verdict, the RX calibration's reference
/// at the RX gain's tables, the channel. Each starts at a mark the run's
/// value differs from (made up for a test), so a result left unwritten
/// shows.
#[test]
fn the_program_writes_its_results_into_the_state() {
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_rx_iq_outcome(crate::calibration::iq::IqCorrection::new(27, -22));
    state.apply_rx_saturation(crate::rx::saturation::PhyRxSaturation {
        saturated_samples: 1,
    });
    state.apply_temperature_outcome(crate::PhyTemperatureOutcome {
        temperature: crate::tracking::Temperature::from_celsius(33),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
    });
    state.commit_rx_gain_tables();
    let before = state.calibration_snapshot(crate::channel::REGISTRATION_CHANNEL);
    let mut log = JournalLog::new(models());
    assert_eq!(program_on(&mut log, &mut state), Ok(()));
    let after = state.calibration_snapshot(crate::channel::REGISTRATION_CHANNEL);
    // The run's values on these models: the sensor's code stays 0, so the
    // third reading is in DAC 10's range.
    assert_eq!(
        (
            after.wifi.rx_iq_coefficient.word(),
            after.wifi.rx_saturation,
            after.common.rxcal_reference_temperature,
        ),
        (
            0,
            crate::rx::saturation::RxSaturation::Clear,
            crate::tracking::Temperature::from_celsius(-76)
        )
    );
    // Each differs from its mark.
    assert_ne!(after.wifi.rx_iq_coefficient, before.wifi.rx_iq_coefficient);
    assert_ne!(after.wifi.rx_saturation, before.wifi.rx_saturation);
    assert_ne!(
        after.common.rxcal_reference_temperature,
        before.common.rxcal_reference_temperature
    );
}

/// Which branch of the ROM's `phy_rfrx_sat_rst` a run of an atom took.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Branch {
    /// `phy_rfrx_sat_rst(0)`: the HAL's `disable_rf_rx_saturation`.
    Off,
    /// `phy_rfrx_sat_rst(1)`: the HAL's `enable_rf_rx_saturation`.
    On,
}

/// An atom's writes over memories filled with `fill`: each write's place
/// and value.
fn atom_writes(
    fill: u32,
    atom: impl FnOnce(&mut Hardware<'_, '_, AsWritten>),
) -> std::vec::Vec<(oer_portable_machine_model::Region, usize, u32)> {
    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, fill);
    with_sensed_hardware(&log, memories, atom).expect("each memory holds its block's window");
    log.accesses()
        .iter()
        .filter(|access| access.direction == oer_portable_machine_model::Direction::Write)
        .map(|access| {
            (
                access.region,
                usize::try_from(access.offset.get()).unwrap(),
                access.value,
            )
        })
        .collect()
}

/// An atom as a function of the word it modifies last: the word it leaves
/// for each word it found, read from its own writes over a memory of zeros
/// and one of ones; and the place it writes first (its marker).
struct Atom {
    marker: (oer_portable_machine_model::Region, usize),
    word: (oer_portable_machine_model::Region, usize),
    set: u32,
    kept: u32,
}

impl Atom {
    fn of(atom: fn(&mut Hardware<'_, '_, AsWritten>)) -> Self {
        let zeros = atom_writes(0, atom);
        let ones = atom_writes(u32::MAX, atom);
        let (first, last) = (zeros[0], zeros[zeros.len() - 1]);
        Self {
            marker: (first.0, first.1),
            word: (last.0, last.1),
            set: last.2,
            kept: ones[ones.len() - 1].2,
        }
    }

    /// The word the atom leaves over `found`.
    fn leaves(&self, found: u32) -> u32 {
        (found & self.kept) | self.set
    }
}

/// The receive side resets the RF RX saturation as the vendor's
/// `phy_bb_init` does: the ROM's `phy_rfrx_sat_rst(0)` (the HAL's
/// disabling branch) before `phy_check_rx_sat`, `phy_rfrx_sat_rst(1)` (its
/// enabling branch) after `phy_set_rx_gain_table` (SOURCE: Blobray
/// `call-arguments`, pin `esp32s31/libphy`, `phy_bb_init` +0x10a and
/// +0x12c; the ROM's branch by `a0`, pin `esp32s31/rom`
/// `phy_rfrx_sat_rst`). Each run of an atom in the receive side's journal
/// is told by what it left in the word it modifies last.
#[test]
fn the_rx_saturation_is_reset_off_before_its_check_and_on_after_the_gain_table() {
    let off = Atom::of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
            .disable_rf_rx_saturation()
    });
    let on = Atom::of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).enable_rf_rx_saturation()
    });
    assert_eq!((off.marker, off.word), (on.marker, on.word));
    let mut log = JournalLog::new(models());
    let answer = over(&mut log, async |timer, hardware, state| {
        receive::<_, _>(timer, hardware, state)
    });
    assert!(answer.is_ok());
    let writes: std::vec::Vec<_> = log
        .accesses()
        .iter()
        .filter(|access| access.direction == oer_portable_machine_model::Direction::Write)
        .map(|access| {
            (
                access.region,
                usize::try_from(access.offset.get()).unwrap(),
                access.value,
            )
        })
        .collect();
    let mut word = 0;
    let mut branches = std::vec::Vec::new();
    for (index, &(region, offset, value)) in writes.iter().enumerate() {
        if (region, offset) == off.marker {
            let left = writes[index..]
                .iter()
                .filter(|&&(r, o, _)| (r, o) == off.word)
                .nth(1)
                .map(|&(_, _, value)| value)
                .expect("an atom modifies its word twice after its marker");
            branches.push(if left == off.leaves(word) {
                Branch::Off
            } else if left == on.leaves(word) {
                Branch::On
            } else {
                panic!("neither branch leaves {left:#x} over {word:#x}")
            });
        }
        if (region, offset) == off.word {
            word = value;
        }
    }
    assert_eq!(branches, [Branch::Off, Branch::On]);
}

/// Before its saturation check the receive side sets bit 26 of the
/// saturation control, as the vendor's `phy_bb_init` does between
/// `phy_rx_table_init` and `phy_rfrx_sat_rst(0)` (SOURCE: Blobray
/// `function-records`, pin `esp32s31/libphy`, `phy_bb_init` +0xf6..+0x104).
/// The word's last write before the disabling branch's marker is the bit's
/// atom over the word it found.
#[test]
fn the_saturation_control_s_bit_26_is_set_before_the_check() {
    let off = Atom::of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
            .disable_rf_rx_saturation()
    });
    let bit = Atom::of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).set_saturation_bit_26()
    });
    assert_eq!(bit.word, off.word);
    let mut log = JournalLog::new(models());
    let answer = over(&mut log, async |timer, hardware, state| {
        receive::<_, _>(timer, hardware, state)
    });
    assert!(answer.is_ok());
    let mut before = 0;
    let mut word = 0;
    for access in log
        .accesses()
        .iter()
        .filter(|access| access.direction == oer_portable_machine_model::Direction::Write)
    {
        let place = (access.region, usize::try_from(access.offset.get()).unwrap());
        if place == off.marker {
            assert_ne!(word, before, "a write before the check");
            assert_eq!(
                word,
                bit.leaves(before),
                "the bit's atom, last before the check"
            );
            return;
        }
        if place == off.word {
            before = word;
            word = access.value;
        }
    }
    panic!("the check's disabling branch runs");
}

/// `phy_set_tx_cfr_mem(32)` written out: the base index read once before
/// the first entry, then the 32 entries in order, each at the base plus
/// its number in the index's byte (0xfa + 31 wraps to 0x19), the first ten
/// 0xe13 and the rest zero (SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM).
#[test]
fn tx_cfr_reads_the_base_once_then_writes_every_entry_in_order() {
    let base_at = |hardware: &mut Hardware<'_, '_, PhyDevices<AsWritten>>| {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
            .set_table_base_index(0xfa);
    };
    let difference = oer_portable_machine_model::compare_runs(
        models,
        |log| {
            over(log, async |_timer, hardware, _state| {
                base_at(hardware);
                crate::calibration::baseband::tx_cfr(hardware);
            })
        },
        |log| {
            over(log, async |_timer, hardware, _state| {
                base_at(hardware);
                assert_eq!(
                    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
                        .table_base_index()
                        .byte(),
                    0xfa
                );
                for number in 0..32_u8 {
                    let data = if number < 10 { 0x0000_0e13 } else { 0 };
                    let index = oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(0xfa)
                        .after(number);
                    assert_eq!(index.byte(), 0xfa_u8.wrapping_add(number));
                    oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(hardware)
                        .write_tx_cfr_entry(data, index);
                }
            })
        },
    );
    assert_eq!(difference, None);
    let mut log = JournalLog::new(models());
    over(&mut log, async |_timer, hardware, _state| {
        crate::calibration::baseband::tx_cfr(hardware);
    });
    let data_writes = log
        .accesses()
        .iter()
        .filter(|access| access.direction == oer_portable_machine_model::Direction::Write)
        .count();
    let reads_before_first_write = log
        .accesses()
        .iter()
        .take_while(|access| access.direction == oer_portable_machine_model::Direction::Read)
        .count();
    // Each entry: the data word, then three read-modify-writes of the
    // command (index, commit set, commit clear).
    assert_eq!(data_writes, 32 * 4, "32 entries");
    assert_eq!(reads_before_first_write, 1, "the base index, once");
}

/// Bluetooth's TX gain initialization over `devices` from a new state: the
/// last wait its record keeps, if any.
fn bluetooth_gain_last(
    devices: PhyDevices<AsWritten>,
) -> Option<(crate::record::WaitSite, crate::record::Cause)> {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let mut state = PhyState::new(PhyConfig::production());
    let _answer = with_sensed_hardware(log, memories, |hardware: &mut Hardware<'_, '_, _>| {
        crate::target_port::bluetooth::bluetooth_tx_gain_init::<_, _>(
            log,
            hardware,
            &mut state,
            crate::tx::chain::TxChainDone::for_tests(),
            crate::analog::pbus::ForceTxRxDepth::Outermost,
        )
    })
    .expect("each memory holds its block's window");
    state.record().last_cause()
}

/// Every wait of Bluetooth's TX gain initialization that runs out is
/// recorded at a site of Bluetooth's own or of a step only it runs, never at
/// one of Wi-Fi's TX calibration: PBUS busy from each command, then each
/// command of the analog bus whose completion alone runs out. The sites met include Bluetooth's
/// TX DC, its TX power's environment, its power detector and its
/// capacitance (its TX power's field write is the TX power's own test's).
#[test]
fn bluetooth_s_gain_faults_are_recorded_at_bluetooth_s_sites() {
    use crate::record::WaitSite as S;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
        AnalogAsWritten, AnalogMaster, HostScript,
    };
    let mut sites = std::collections::BTreeSet::new();
    for from in 0..400 {
        let mut devices = models();
        devices.fe.pbus = oer_ip_espressif_fe_model::pbus::Pbus::new(PbusScript::StuckFrom(from));
        if let Some((site, _)) = bluetooth_gain_last(devices) {
            sites.insert(std::format!("{site:?}"));
        }
        // One completion that runs out, the bus idle again after it: the
        // level's take-down does not write over the fault's site.
        let mut devices = models();
        let commands: &'static [usize] = std::vec![from].leak();
        devices.analog = AnalogMaster::new(
            HostScript::BusyAfter {
                commands,
                busy: oer_portable_time_values::Duration::from_micros(1_000),
            },
            AnalogAsWritten::behind_the_sensor_s_power_on(),
        );
        if let Some((site, _)) = bluetooth_gain_last(devices) {
            sites.insert(std::format!("{site:?}"));
        }
    }
    for wifi in [
        S::TxDcOffset,
        S::TxDcPowerDetector,
        S::TxDcPowerDetectorSearch,
        S::TxCapEnvironment,
        S::TxPowerEnvironment,
        S::TxIqEnvironment,
        S::TxCapField,
        S::TxPowerField,
        S::TxPowerFrequency,
        S::TxPower,
    ] {
        assert!(
            !sites.contains(&std::format!("{wifi:?}")),
            "{wifi:?} in {sites:?}"
        );
    }
    for bluetooth in [
        S::BluetoothTxDcOffset,
        S::BluetoothTxPowerEnvironment,
        S::BluetoothTxDcPowerDetector,
        S::BluetoothTxCapField,
    ] {
        assert!(
            sites.contains(&std::format!("{bluetooth:?}")),
            "{bluetooth:?} not in {sites:?}"
        );
    }
}
