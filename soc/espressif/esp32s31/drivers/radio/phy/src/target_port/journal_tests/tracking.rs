//! The calibration tracking's program on the journal over the devices'
//! models: each branch's whole trace against the vendor's order written
//! out, the grant's two edges where that order puts them, and a fault in
//! each branch's innermost scope with the take-downs that follow, the
//! compensation's restore and the grant's release last.

use crate::record::Cause;
use oer_ip_espressif_fe_block::registers::{
    frequency_parameter_1_status::BasebandMode,
    table_memory_index_source::ForceDigitalGainEnable as PhyForcedDigitalGain,
};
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
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Answers, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::radio::places::journal::JournalPlaces;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use crate::{
    PhyConfig, PhyState,
    analog::pbus::{ForceTxRx, ForceTxRxDepth},
    channel::ChannelRequest,
    fault::PhyFault,
    record::WaitSite,
    target_port::{NoopPhyObserver, PhyGrantProtectPort, tracking::calibration},
    tracking::decision::{Branch, Busy, Common, Decided, Measured, TrackingDecision},
    tracking::parameters::CalibrationProgress,
};

type Hardware<'a, 'b, A> = SensedHardware<
    'a,
    JournalPlaces<'b, A, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The calibration's threshold no shift misses: both its branches run.
const DUE: u16 = 0;

/// The calibration's threshold of the runs that select by the references:
/// the vendor's (`phy_cal_param_track`).
const THRESHOLD: u16 = 30;

/// The state's temperature, as a value.
fn temperature_of(
    state: &PhyState,
) -> oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature {
    state.temperature()
}

/// The decision a policy with the vendor's numbers makes on `measured`
/// over `state`: the RFPLL at a shift of 15, the TX power at 10, each
/// calibration branch at `calibration`.
fn vendor_decided(state: &PhyState, measured: Measured, calibration: u16) -> Decided {
    use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;
    let inputs =
        state.tracking_inputs(&measured, oer_portable_time_values::Instant::from_micros(0));
    let at = |shift: TemperatureShift, threshold: u16| {
        if shift >= TemperatureShift::from_degrees(threshold) {
            Branch::Run
        } else {
            Branch::Keep
        }
    };
    measured.decide(TrackingDecision {
        rfpll: at(inputs.rfpll, 15),
        tx_power: at(inputs.tx_power, 10),
        common: match at(inputs.common, calibration) {
            Branch::Run => Common::Run(Busy::GoOn),
            Branch::Keep => Common::Keep,
        },
        transmit: at(inputs.transmit, calibration),
    })
}

/// How a test's pass is decided: as written, or by the vendor's numbers
/// with the calibration's threshold given.
#[derive(Clone, Copy, Debug)]
enum Decide {
    Fixed(TrackingDecision),
    Vendor(u16),
}

/// Every branch runs.
const ALL: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Run,
    common: Common::Run(Busy::GoOn),
    transmit: Branch::Run,
};

/// No branch runs.
const NONE: TrackingDecision = TrackingDecision {
    rfpll: Branch::Keep,
    tx_power: Branch::Keep,
    common: Common::Keep,
    transmit: Branch::Keep,
};

/// The pass decided as `how` says, on `measured` over `state`.
fn decided(state: &PhyState, measured: Measured, how: Decide) -> Decided {
    match how {
        Decide::Fixed(decision) => measured.decide(decision),
        Decide::Vendor(threshold) => vendor_decided(state, measured, threshold),
    }
}

/// The models of a pass: PBUS and every analog host idle at once, the
/// baseband enabled, the synthesizer ready at once, the estimator ready
/// at once with no offset under a small power, the SAR ready at once with
/// a sample that moves; `change` changes one of them.
fn models(change: impl FnOnce(&mut PhyDevices<FromFacts>)) -> PhyDevices<FromFacts> {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::with_the_sensor_at(WARM_RANGE),
        ),
        FromFacts,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(0),
        beside: 0,
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([0, 0, 0x40]),
        signal: Signal::Constant([0; 4]),
    });
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(0),
        samples: Samples::Cycling {
            base: 0x0f0,
            step: 37,
            period: 211,
        },
    });
    devices.temperature =
        oer_soc_espressif_esp32s31_testing_models::phy::temperature::TemperatureSensor::new(
            oer_soc_espressif_esp32s31_testing_models::phy::temperature::SensorOutput::Code(
                WARM_CODE,
            ),
        );
    change(&mut devices);
    devices
}

/// The models' sensor code, which reads [`WARM`].
const WARM_CODE: u8 = 183;

/// The byte of the range that holds it, DAC 5's, where an earlier reading
/// left the sensor.
const WARM_RANGE: u8 = 0x25;

/// The temperature the models' sensor reads in that range: above 94, in another Wi-Fi PHY-I2C band than a state at zero,
/// so a pass from it changes the band.
const WARM: i16 = 115;

fn ready() -> PhyDevices<FromFacts> {
    models(|_| {})
}

/// The grant protect over the run's journal: each edge with the number of
/// accesses the journal held when it came.
struct Grant<'l, A: Answers> {
    log: &'l JournalLog<A>,
    edges: std::vec::Vec<(bool, usize)>,
}

impl<A: Answers> Grant<'_, A> {
    /// The request's edge of the vendor's order, where that order writes it.
    fn request(&mut self) {
        self.edges.push((true, self.log.accesses().len()));
    }

    /// The release's edge of the vendor's order, where that order writes it.
    fn release(&mut self) {
        self.edges.push((false, self.log.accesses().len()));
    }
}

/// The request held: its end keeps the release where it comes.
struct Held<'g, 'l, A: Answers> {
    grant: &'g mut Grant<'l, A>,
}

impl<A: Answers> Drop for Held<'_, '_, A> {
    fn drop(&mut self) {
        self.grant.release();
    }
}

impl<'l, A: Answers> PhyGrantProtectPort for Grant<'l, A> {
    type Protected<'a>
        = Held<'a, 'l, A>
    where
        Self: 'a;

    fn protect(&mut self) -> Held<'_, 'l, A> {
        self.request();
        Held { grant: self }
    }
}

/// The results a pass writes into the state: the references and the
/// temperature, the D-codes, Wi-Fi's TX DC rows, the RX gain's tables and
/// the channel.
fn results(
    state: &PhyState,
) -> (
    [oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature; 3],
    crate::analog::dcode::Dcodes,
    [crate::TransmitDcPoints; 3],
    crate::rx::gain_calibration::PhyRxGainTables,
) {
    (
        state.calibration_references(),
        state.tx_results().dcode(),
        state.tx_results().dc().power_detector_rows(),
        state.rx_gain_tables(),
    )
}

/// What a run left: its answer, the state after it, the grant's edges.
struct Ran<T> {
    answer: T,
    state: PhyState,
    edges: std::vec::Vec<(bool, usize)>,
}

/// `run` over the chip's blocks of `log` and a grant over it, TSENS
/// acquired, from a new state `prepare` set.
fn over<A: Answers, T>(
    log: &mut JournalLog<A>,
    prepare: impl FnOnce(&mut PhyState),
    run: impl AsyncFnOnce(
        &oer_portable_machine_model::JournalLog<A>,
        &mut Hardware<'_, '_, A>,
        &mut Grant<'_, A>,
        &mut PhyState,
    ) -> T,
) -> Ran<T> {
    let log = &*log;
    let mut state = PhyState::new(PhyConfig::production());
    prepare(&mut state);
    let mut grant = Grant {
        log,
        edges: std::vec::Vec::new(),
    };
    let answer = with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, A>| {
        super::run(run(log, hardware, &mut grant, &mut state))
    });
    Ran {
        answer,
        state,
        edges: grant.edges,
    }
}

/// The temperature `celsius`, as a sensor read gives it.
const fn at(celsius: i16) -> crate::PhyTemperatureOutcome {
    crate::PhyTemperatureOutcome {
        temperature: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(celsius),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
    }
}

/// The channel the state is tuned to: 11 at the bandwidth image 1, which
/// the transmit branch's bandwidth 0 departs from and returns to.
const TUNED: ChannelRequest = ChannelRequest {
    frequency: crate::analog::rfpll::table_frequency!(11),
    width: oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz40SecondaryAbove,
};

/// A state whose common reference is the temperature: only the transmit
/// branch is due at [`THRESHOLD`].
fn transmit_due(state: &mut PhyState) {
    fresh(state);
    state.apply_temperature_outcome(at(50));
    state.commit_common_reference(temperature_of(state));
}

/// A state for a pass on [`TUNED`], both references and the temperature at
/// zero, its D-codes and its TX DC rows other than any the models
/// give, so that each write of the pass shows.
fn fresh(state: &mut PhyState) {
    state.set_dcodes(crate::analog::dcode::ChannelDcodes::of([0x5a; 8]));
    state.set_power_detector_rows([crate::TransmitDcPoints::of([0x1a5; 4]); 3]);
}

/// The program's pass with `threshold` over a state `prepare` set.
fn program<A: Answers>(
    log: &mut JournalLog<A>,
    prepare: impl FnOnce(&mut PhyState),
    threshold: u16,
) -> Ran<Result<CalibrationProgress, crate::fault::PhyFault>> {
    over(log, prepare, async |timer, hardware, grant, state| {
        let decided = vendor_decided(state, Measured::new(temperature_of(state)), threshold);
        calibration::<_, _, _, _>(
            timer,
            hardware,
            grant,
            &mut NoopPhyObserver,
            state,
            TUNED,
            decided.calibration(),
        )
    })
}

/// Which branches the vendor order runs.
#[derive(Clone, Copy, Debug)]
enum Branches {
    Both,
    Transmit,
}

/// The common branch's steps inside its baseband off: the RX gain over
/// the state's tables, then the channel's restore nested in the branch's
/// force.
fn common_inner<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault> {
    let parameters = state.rx_gain_init_parameters();
    let (tables, record) = state.rx_gain_tables_and_record();
    crate::rx::gain::rx_gain::<_, _>(timer, hardware, parameters, tables, record)?;
    let request = TUNED;
    crate::target_port::channel::channel::<_, _, _>(
        timer,
        hardware,
        &mut NoopPhyObserver,
        state,
        ForceTxRxDepth::Outermost.nested(),
        request,
    )
    .map(|_| ())
}

/// The common branch's steps inside its force: the PBUS clear, the
/// D-code, the baseband's disable, [`common_inner`] and, whatever it
/// answered, the MAC's baseband enabled.
fn common_forced<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault> {
    crate::analog::pbus::pbus_clear::<_>(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::TrackingPbusClear,
    )?;
    let codes = crate::analog::dcode::dcode::<_>(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::TrackingDcode,
    )?;
    state.set_dcodes(codes);
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(hardware)
        .set_wifi(oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Disabled);
    let inner = common_inner(timer, hardware, state);
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(hardware).enable_mac_side();
    inner
}

/// The transmit branch's steps inside its bandwidth 0: Wi-Fi's TX DC
/// through the power detector over the state's rows in their place,
/// the gain published from them and its pair's force again.
fn transmit_inner<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault> {
    let mut observer = NoopPhyObserver;
    let slot = crate::target_port::ObserverSlot::new(&mut observer);
    let (dc, record) = state.tx_dc_and_record();
    let _measurements = crate::target_port::calibration::tx_dc_pwdet::<_, _>(
        timer,
        hardware,
        dc,
        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
        &mut crate::target_port::calibration::Conversions(&slot),
        record,
    )?;
    let image = state.wifi_tracking_gain_image(TUNED.frequency, state.wifi_tx_gain_base());
    crate::hardware::publish_phy_tx_gain_memory(hardware, &image);
    crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Hold);
    Ok(())
}

/// The transmit branch's steps inside its forced gain: the PBUS clear,
/// the baseband's disable and the bandwidth 0, [`transmit_inner`] and,
/// whatever it answered, the bandwidth restored and the MAC's baseband
/// enabled.
fn transmit_gained<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault> {
    crate::analog::pbus::pbus_clear::<_>(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::TrackingPbusClear,
    )?;
    let width = TUNED.width;
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(hardware)
        .set_wifi(oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Disabled);
    crate::hardware::configure_phy_channel_bandwidth(
        hardware,
        oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz20,
    );
    let inner = transmit_inner(timer, hardware, state);
    crate::hardware::configure_phy_channel_bandwidth(hardware, width);
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(hardware).enable_mac_side();
    inner
}

/// The compensation's restore, then the grant's release.
fn release<A: Answers>(hardware: &mut Hardware<'_, '_, A>, grant: &mut Grant<'_, A>) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .restore_tx_gain_compensation();
    grant.release();
}

/// `phy_cal_param_track`'s two branches written out, step by step
/// (SOURCE: libphy `phy_cal_param_track`, read with Blobray): the common
/// branch's grant, force, PBUS clear, D-code,
/// baseband off, RX gain, channel, MAC's baseband on, force released,
/// compensation restored, grant released; the transmit branch's grant,
/// hardware frequency off and its 2 µs, force, digital gain on, PBUS
/// clear, baseband off, bandwidth 0, Wi-Fi's TX DC, its gain, bandwidth
/// restored, MAC's baseband on, digital gain off, force released,
/// hardware frequency on, compensation restored, grant released. A fault
/// inside a branch skips its later steps and runs the take-downs of what
/// it opened, the transmit branch then not run; each branch's reference
/// written at its end.
fn vendor_order<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    grant: &mut Grant<'_, A>,
    state: &mut PhyState,
    branches: Branches,
) -> Result<CalibrationProgress, crate::fault::PhyFault> {
    // Each branch's reference is the temperature that decided it (the
    // vendor commits the reading its channel's restore made, which the
    // pass's pair states).
    let decided_at = temperature_of(state);
    let mut progress = CalibrationProgress::default();
    if matches!(branches, Branches::Both) {
        grant.request();
        crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Hold);
        let steps = common_forced(timer, hardware, state);
        crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Release);
        release(hardware, grant);
        steps?;
        state.commit_common_reference(decided_at);
        progress.common = crate::tracking::parameters::CommonProgress::Committed { heard: None };
    }
    grant.request();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .set_baseband_mode(BasebandMode::Calibration);
    crate::wait::short_settle(timer, crate::wait::SETTLE_TWO_MICROS);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .observe_software_frequency_boundary();
    crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Hold);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
        .configure_forced_digital_gain(
            PhyForcedDigitalGain::Enabled,
            oer_ip_espressif_fe_block::clocks::DigitalGain::new(-120),
        );
    let steps = transmit_gained(timer, hardware, state);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
        .configure_forced_digital_gain(
            PhyForcedDigitalGain::Disabled,
            oer_ip_espressif_fe_block::clocks::DigitalGain::new(-120),
        );
    crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Release);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .set_baseband_mode(BasebandMode::Idle);
    release(hardware, grant);
    steps?;
    state.commit_transmit_reference(decided_at);
    progress.transmit = crate::tracking::parameters::Commit::Committed;
    Ok(progress)
}

/// A run of the program or of the vendor order, the port's refusals
/// unwrapped.
type Answered = Ran<Result<CalibrationProgress, crate::fault::PhyFault>>;

/// The journals' difference, if any.
type Difference =
    Option<oer_portable_machine_model::Difference<oer_portable_machine_model::Unmarked>>;

/// The program's run and the vendor order's over `make`'s models from a
/// state `prepare` set: their journals compared, both answers and both
/// grants' edges.
fn compared(
    make: impl Fn() -> PhyDevices<FromFacts>,
    prepare: fn(&mut PhyState),
    threshold: u16,
    branches: Branches,
) -> (Difference, [Answered; 2]) {
    let mut first = None;
    let mut second = None;
    let difference = oer_portable_machine_model::compare_runs(
        make,
        |log| {
            let ran = program(log, prepare, threshold);
            first = Some(Ran {
                answer: ran.answer,
                state: ran.state,
                edges: ran.edges,
            });
        },
        |log| {
            second = Some(over(log, prepare, async |timer, hardware, grant, state| {
                vendor_order(timer, hardware, grant, state, branches)
            }));
        },
    );
    let (Some(ours), Some(vendor)) = (first, second) else {
        panic!("both runs ran")
    };
    assert_eq!(
        results(&ours.state),
        results(&vendor.state),
        "the program writes the vendor order's results"
    );
    (difference, [ours, vendor])
}

/// Both branches due: the program's trace is the vendor's, each branch
/// bracketed by its grant where the vendor's is, both references written
/// at the temperature that decided them, not the one the channel read.
#[test]
fn both_branches_trace_the_vendor_s_order() {
    let (difference, [ours, vendor]) = compared(ready, fresh, DUE, Branches::Both);
    assert_eq!(difference, None);
    assert_eq!(
        ours.answer,
        Ok(CalibrationProgress {
            common: crate::tracking::parameters::CommonProgress::Committed { heard: None },
            transmit: crate::tracking::parameters::Commit::Committed,
        })
    );
    assert_eq!(ours.answer, vendor.answer);
    assert_eq!(ours.edges, vendor.edges);
    assert_eq!(ours.edges.len(), 4);
    let mut seeded = PhyState::new(PhyConfig::production());
    fresh(&mut seeded);
    let (_, codes, rows, _) = results(&ours.state);
    let (_, seeded_codes, seeded_rows, _) = results(&seeded);
    assert_ne!(codes, seeded_codes, "the D-codes are written");
    assert_ne!(rows, seeded_rows, "the TX DC rows are written");
    let [temperature, common, transmit] = ours
        .state
        .calibration_references()
        .map(oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::celsius);
    assert_eq!((common, transmit), (0, 0), "the decided 0");
    assert_eq!(temperature, WARM, "the channel's reading");
}

/// The transmit branch's reference is the temperature that decided it,
/// not the reading the common branch's channel made after it (the
/// vendor's `phy_cal_param_track` commits that reading): both
/// branches decided at 0, the channel reading [`WARM`].
#[test]
fn the_transmit_branch_s_reference_is_the_temperature_that_decided_it() {
    let mut log = JournalLog::new(ready());
    let ran = program(&mut log, fresh, DUE);
    assert_eq!(
        ran.answer,
        Ok(CalibrationProgress {
            common: crate::tracking::parameters::CommonProgress::Committed { heard: None },
            transmit: crate::tracking::parameters::Commit::Committed,
        })
    );
    let [temperature, _, transmit] = ran
        .state
        .calibration_references()
        .map(oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::celsius);
    assert_eq!(temperature, WARM, "the channel's reading");
    assert_eq!(transmit, 0, "the deciding temperature");
}

/// The transmit branch alone: the common one's reference is at the
/// temperature, the transmit one's 50 below it.
#[test]
fn the_transmit_branch_alone_traces_the_vendor_s_order() {
    let (difference, [ours, vendor]) = compared(ready, transmit_due, THRESHOLD, Branches::Transmit);
    assert_eq!(difference, None);
    assert_eq!(
        ours.answer,
        Ok(CalibrationProgress {
            common: crate::tracking::parameters::CommonProgress::NotRun,
            transmit: crate::tracking::parameters::Commit::Committed,
        })
    );
    assert_eq!(ours.edges, vendor.edges);
    assert_eq!(ours.edges.len(), 2);
}

/// A branch that ended is not run again at the same delta: the second
/// pass over the first's state, at the same temperature, touches nothing
/// and asks no grant.
#[test]
fn a_branch_that_ended_is_not_repeated_at_the_same_delta() {
    let mut log = JournalLog::new(ready());
    let first = program(&mut log, transmit_due, THRESHOLD);
    assert!(first.answer.is_ok(), "{:?}", first.answer);
    let after = first.state;
    let log = JournalLog::new(ready());
    let mut state = after;
    let decided = vendor_decided(&state, Measured::new(temperature_of(&state)), THRESHOLD);
    let mut grant = Grant {
        log: &log,
        edges: std::vec::Vec::new(),
    };
    let answer = with_sensed_hardware(&log, |hardware: &mut Hardware<'_, '_, _>| {
        calibration::<_, _, _, _>(
            &log,
            hardware,
            &mut grant,
            &mut NoopPhyObserver,
            &mut state,
            TUNED,
            decided.calibration(),
        )
    });
    assert_eq!(answer, Ok(CalibrationProgress::default()));
    assert!(grant.edges.is_empty());
    assert!(log.accesses().is_empty());
}

/// The places of `log`'s accesses.
fn places<A: Answers>(
    log: &JournalLog<A>,
) -> std::vec::Vec<(
    oer_portable_machine_model::Place,
    oer_portable_machine_model::Direction,
)> {
    log.accesses()
        .iter()
        .map(|access| (access.place(), access.direction))
        .collect()
}

/// A fault in a branch's innermost scope: the trace is the vendor
/// order's cut at the fault, with every take-down of what the branch
/// opened in the reverse of its set-up; the last access is the
/// compensation's restore, then the grant's release, and nothing after
/// it; the transmit branch did not run after a failed common one.
fn a_fault_ends_in_the_take_downs(
    make: fn() -> PhyDevices<FromFacts>,
    prepare: fn(&mut PhyState),
    threshold: u16,
    branches: Branches,
    fault: fn(Option<(WaitSite, Cause)>) -> bool,
) {
    let (difference, [ours, vendor]) = compared(make, prepare, threshold, branches);
    assert_eq!(difference, None);
    assert!(ours.answer.is_err(), "the pass fails: {:?}", ours.answer);
    let last = ours.state.record().last_cause();
    assert!(fault(last), "{last:?}");
    assert_eq!(ours.answer, vendor.answer);
    assert_eq!(ours.edges, vendor.edges);
    // One branch ran: its grant set, then released last.
    let [(true, _), (false, released)] = ours.edges[..] else {
        panic!("one grant, released: {:?}", ours.edges)
    };
    let mut log = JournalLog::new(make());
    let _ran = program(&mut log, prepare, threshold);
    let trace = places(&log);
    assert_eq!(released, trace.len(), "nothing after the grant's release");
    let restore = {
        let mut log = JournalLog::new(make());
        let _ran = over(&mut log, fresh, async |_timer, hardware, _grant, _state| {
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                .restore_tx_gain_compensation();
        });
        let acquired = {
            let mut log = JournalLog::new(make());
            over(
                &mut log,
                fresh,
                async |_timer, _hardware, _grant, _state| {},
            );
            places(&log).len()
        };
        places(&log)[acquired..].to_vec()
    };
    assert!(
        trace.ends_with(&restore),
        "the compensation's restore is the last access"
    );
}

/// The common row: the estimator never ready stops the RX gain inside
/// the baseband off; the MAC's baseband is enabled, the force released,
/// the compensation restored and the grant released.
#[test]
fn a_failed_rx_gain_ends_in_the_common_branch_s_take_downs() {
    a_fault_ends_in_the_take_downs(
        || {
            models(|devices| {
                devices.fe.estimator = Estimator::new(EstimatorScript {
                    ready: Readiness::For(0),
                    beside: 0,
                    activity: Activity::First(0),
                    accumulators: Accumulators::Constant([0, 0, 0x40]),
                    signal: Signal::Constant([0; 4]),
                });
            })
        },
        fresh,
        DUE,
        Branches::Both,
        |last| last == Some((WaitSite::RxGain, Cause::EstimatorReady)),
    );
}

/// The common row's other step: the channel's restore stopped inside it,
/// on the bus (its temperature's or its TX capacitance's), the RX gain
/// before it whole.
#[test]
fn a_failed_channel_restore_ends_in_the_common_branch_s_take_downs() {
    a_fault_ends_in_the_take_downs(
        stuck_in_the_channel,
        fresh,
        DUE,
        Branches::Both,
        in_the_channel_s_bus,
    );
}

/// The models with the bus's hosts busy from the fewest commands for
/// which the pass passes its RX gain and stops in the channel's restore.
fn stuck_in_the_channel() -> PhyDevices<FromFacts> {
    let commands = (0..4_096)
        .find(|commands| {
            let mut log = JournalLog::new(stuck_from(*commands));
            let ran = program(&mut log, fresh, DUE);
            ran.answer.is_err() && in_the_channel_s_bus(ran.state.record().last_cause())
        })
        .expect("the channel's restore reaches the bus after the RX gain");
    stuck_from(commands)
}

/// The record's last wait is the channel step's bus: its temperature's or
/// its TX capacitance's.
fn in_the_channel_s_bus(last: Option<(WaitSite, Cause)>) -> bool {
    matches!(
        last,
        Some((
            WaitSite::ChannelTemperature | WaitSite::ChannelTxCap,
            Cause::AnalogBus
        ))
    )
}

fn stuck_from(commands: usize) -> PhyDevices<FromFacts> {
    models(|devices| {
        devices.analog = AnalogMaster::new(
            HostScript::StuckFrom(commands),
            AnalogAsWritten::behind_the_sensor_s_power_on(),
        );
    })
}

/// The transmit row: the power detector's SAR never ready stops Wi-Fi's
/// TX DC inside the bandwidth 0; the bandwidth is restored, the MAC's
/// baseband enabled, the digital gain released, the force released, the
/// hardware frequency control on, the compensation restored and the grant
/// released.
#[test]
fn a_failed_tx_dc_ends_in_the_transmit_branch_s_take_downs() {
    a_fault_ends_in_the_take_downs(
        || {
            models(|devices| {
                devices.fe.sar = Sar::new(SarScript {
                    ready: Conversion::Never,
                    samples: Samples::Cycling {
                        base: 0x0f0,
                        step: 37,
                        period: 211,
                    },
                });
            })
        },
        transmit_due,
        THRESHOLD,
        Branches::Transmit,
        |last| last == Some((WaitSite::TxDcPowerDetectorSearch, Cause::SarReady)),
    );
}

/// Each fault of a pass is recorded at its own site: the PBUS clear's
/// force tests (PBUS busy from the first), the D-code's (the synthesizer
/// never ready), the RX gain's (the estimator never ready) and Wi-Fi's TX
/// DC's search (the SAR never ready).
#[test]
fn each_fault_is_recorded_at_the_tracking_s_site() {
    type Case = (
        fn() -> PhyDevices<FromFacts>,
        fn(&mut PhyState),
        u16,
        (WaitSite, Cause),
    );
    let cases: [Case; 4] = [
        (
            || {
                models(|devices| {
                    devices.fe.pbus =
                        oer_soc_espressif_esp32s31_testing_models::phy::devices::pbus_of(
                            PbusScript::StuckFrom(0),
                        );
                })
            },
            fresh,
            DUE,
            (WaitSite::TrackingPbusClear, Cause::Pbus),
        ),
        (
            || {
                models(|devices| {
                    devices.fe.frequency =
                        FrequencySynthesizer::with_readiness(0, FrequencyReadiness::Never);
                })
            },
            fresh,
            DUE,
            (WaitSite::TrackingDcode, Cause::FrequencyReady),
        ),
        (
            || {
                models(|devices| {
                    devices.fe.estimator = Estimator::new(EstimatorScript {
                        ready: Readiness::For(0),
                        beside: 0,
                        activity: Activity::First(0),
                        accumulators: Accumulators::Constant([0, 0, 0x40]),
                        signal: Signal::Constant([0; 4]),
                    });
                })
            },
            fresh,
            DUE,
            (WaitSite::RxGain, Cause::EstimatorReady),
        ),
        (
            || {
                models(|devices| {
                    devices.fe.sar = Sar::new(SarScript {
                        ready: Conversion::Never,
                        samples: Samples::Cycling {
                            base: 0x0f0,
                            step: 37,
                            period: 211,
                        },
                    });
                })
            },
            transmit_due,
            THRESHOLD,
            // The SAR's first wait is the search's: the procedure's own site.
            (WaitSite::TxDcPowerDetectorSearch, Cause::SarReady),
        ),
    ];
    for (make, prepare, threshold, expected) in cases {
        let mut log = JournalLog::new(make());
        let ran = program(&mut log, prepare, threshold);
        assert_eq!(ran.answer.map(|_| ()), Err(crate::fault::PhyFault));
        assert_eq!(ran.state.record().last_cause(), Some(expected));
    }
}

/// A state whose common reference is the temperature, [`WARM`] (what the
/// pass's measurement reads), and whose transmit reference is `delta`
/// below it.
fn transmit_behind(state: &mut PhyState, delta: i16) {
    fresh(state);
    state.apply_temperature_outcome(at(WARM - delta));
    state.commit_transmit_reference(temperature_of(state));
    state.apply_temperature_outcome(at(WARM));
    state.commit_common_reference(temperature_of(state));
}

/// The transmit branch is decided by the threshold the pass is given,
/// never the state's own (30): at a delta of 20 a threshold of 10 runs it,
/// at a delta of 35 a threshold of 40 does not. The journal and the
/// grant show whether it ran.
#[test]
fn the_transmit_branch_is_decided_by_the_threshold_given() {
    for (delta, threshold, runs) in [(20, 10, true), (35, 40, false)] {
        let mut log = JournalLog::new(ready());
        let ran = program(&mut log, |state| transmit_behind(state, delta), threshold);
        assert_eq!(
            ran.answer,
            Ok(CalibrationProgress {
                common: crate::tracking::parameters::CommonProgress::NotRun,
                transmit: if runs {
                    crate::tracking::parameters::Commit::Committed
                } else {
                    crate::tracking::parameters::Commit::NotRun
                },
            }),
            "{threshold:?}"
        );
        assert_eq!(ran.edges.len(), if runs { 2 } else { 0 }, "{threshold:?}");
        let acquired = {
            let mut log = JournalLog::new(ready());
            let _ran = over(
                &mut log,
                fresh,
                async |_timer, _hardware, _grant, _state| {},
            );
            places(&log).len()
        };
        assert_eq!(
            places(&log).len() > acquired,
            runs,
            "{threshold:?}: the branch's accesses"
        );
    }
}

// The pass: `phy_param_track_tot`'s children in the vendor's order.

/// A state for a whole pass: [`fresh`] at 60, the temperature the TX
/// power's own tests run its gain over.
fn warm(state: &mut PhyState) {
    fresh(state);
    state.apply_temperature_outcome(at(60));
}

/// The program's pass over a state `prepare` set: the measurement, then
/// the pass decided as `how` says on it.
fn pass<A: Answers>(
    log: &mut JournalLog<A>,
    prepare: impl FnOnce(&mut PhyState),
    how: Decide,
) -> Ran<Result<crate::tracking::parameters::PhyParamTrackingOutcome, crate::fault::PhyFault>> {
    over(log, prepare, async |timer, hardware, grant, state| {
        let measured =
            crate::target_port::pass::measure(timer, hardware, state, &mut NoopPhyObserver)?;
        let decided = decided(state, measured, how);
        crate::target_port::pass::pass::<_, _, _, _>(
            timer,
            hardware,
            grant,
            &mut NoopPhyObserver,
            state,
            TUNED,
            decided,
        )
    })
}

/// The pass's steps, in their order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Child {
    Temperature,
    Rfpll,
    WifiI2c,
    TxPower,
    Calibration,
}

/// The pass written out in its order: the temperature measured first (the
/// vendor's last child of `phy_param_track_tot`, before the pass here: the
/// owner's word, 2026-12-14), the decision made on it, then
/// `phy_param_track_tot`'s children in its order (SOURCE: libphy
/// `phy_param_track_tot`): the RFPLL capacitance, the Wi-Fi PHY-I2C band,
/// the Wi-Fi TX power, the calibration tracking, each as the decision names
/// it. Each child's answer is its part of the outcome; a step that fails
/// ends the order there, named. Before each step, the analog bus's commands
/// so far are kept in `commands`.
fn vendor_pass(
    timer: &oer_portable_machine_model::JournalLog<PhyDevices<FromFacts>>,
    hardware: &mut Hardware<'_, '_, PhyDevices<FromFacts>>,
    grant: &mut Grant<'_, PhyDevices<FromFacts>>,
    state: &mut PhyState,
    how: Decide,
    commands: &mut std::vec::Vec<(Child, usize)>,
) -> Result<crate::tracking::parameters::PhyParamTrackingOutcome, Child> {
    let mut before = |child, grant: &Grant<'_, PhyDevices<FromFacts>>| {
        commands.push((child, grant.log.answers().analog.commands()));
    };
    before(Child::Temperature, grant);
    let temperature = crate::analog::temperature::temperature(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::TrackingTemperature,
    )
    .map_err(|_| Child::Temperature)?;
    state.apply_temperature_outcome(temperature);
    let decided = decided(state, Measured::new(temperature.temperature), how);
    let decision = decided.decision();
    before(Child::Rfpll, grant);
    let rfpll_corrected = crate::target_port::tracking::rfpll::<_, _, _>(
        timer,
        hardware,
        grant,
        state,
        TUNED,
        decision.rfpll,
    )
    .map_err(|_| Child::Rfpll)?;
    before(Child::WifiI2c, grant);
    let wifi_i2c_changed =
        crate::tracking::i2c::track(timer, hardware, state).map_err(|_| Child::WifiI2c)?;
    before(Child::TxPower, grant);
    let wifi = crate::target_port::tracking::tx_power::<_, _, _>(
        timer,
        hardware,
        grant,
        state,
        TUNED,
        decision.tx_power,
    );
    before(Child::Calibration, grant);
    let calibration = calibration::<_, _, _, _>(
        timer,
        hardware,
        grant,
        &mut NoopPhyObserver,
        state,
        TUNED,
        decided.calibration(),
    )
    .map_err(|_| Child::Calibration)?;
    Ok(crate::tracking::parameters::PhyParamTrackingOutcome {
        rfpll_corrected,
        wifi_i2c_changed,
        tx_power: crate::tracking::parameters::TxPowerProgress { wifi },
        calibration,
    })
}

/// The program's pass, as it ran.
type OurPass =
    Ran<Result<crate::tracking::parameters::PhyParamTrackingOutcome, crate::fault::PhyFault>>;

/// The vendor order's pass, as it ran: a failure names its child.
type VendorPass = Ran<Result<crate::tracking::parameters::PhyParamTrackingOutcome, Child>>;

/// The program's pass and the vendor order's over `make`'s models, from a
/// state `prepare` set, under `policy`: the journals' difference, both
/// answers, both states' results and grants' edges, and the bus's
/// commands before each child of the vendor order.
fn compared_pass(
    make: impl Fn() -> PhyDevices<FromFacts>,
    prepare: fn(&mut PhyState),
    how: Decide,
) -> (
    Difference,
    OurPass,
    VendorPass,
    std::vec::Vec<(Child, usize)>,
) {
    let mut ours = None;
    let mut theirs = None;
    let mut commands = std::vec::Vec::new();
    let difference = oer_portable_machine_model::compare_runs(
        make,
        |log| ours = Some(pass(log, prepare, how)),
        |log| {
            theirs = Some(over(log, prepare, async |timer, hardware, grant, state| {
                vendor_pass(timer, hardware, grant, state, how, &mut commands)
            }));
        },
    );
    let (Some(ours), Some(theirs)) = (ours, theirs) else {
        panic!("both passes ran")
    };
    (difference, ours, theirs, commands)
}

/// A whole pass, both calibration branches due and the RFPLL correcting:
/// the trace is the vendor order's, the outcome names what each child
/// committed, the RFPLL's correction and the calibration's two branches
/// among them, and the state's results are the vendor order's.
#[test]
fn the_pass_traces_the_vendor_s_order_and_reports_each_child() {
    let (difference, ours, theirs, _) = compared_pass(ready, warm, Decide::Fixed(ALL));
    assert_eq!(difference, None);
    let Ok(outcome) = ours.answer else {
        panic!("the pass ends: {:?}", ours.answer)
    };
    assert_eq!(Ok(outcome), theirs.answer);
    assert_eq!(
        outcome.rfpll_corrected,
        crate::tracking::parameters::Updated::Updated,
        "the RFPLL corrects"
    );
    assert_eq!(
        outcome.wifi_i2c_changed,
        crate::tracking::parameters::Updated::Updated
    );
    assert_eq!(
        outcome.calibration,
        CalibrationProgress {
            common: crate::tracking::parameters::CommonProgress::Committed { heard: None },
            transmit: crate::tracking::parameters::Commit::Committed,
        }
    );
    assert_eq!(results(&ours.state), results(&theirs.state));
    assert_eq!(ours.edges, theirs.edges);
}

/// The same state with the RFPLL off by the policy: the trace is the
/// vendor order's without the RFPLL (its grant, its bus commands, its
/// memory), and the outcome names no correction.
#[test]
fn a_pass_without_the_rfpll_writes_none_of_it() {
    let without = Decide::Fixed(TrackingDecision {
        rfpll: Branch::Keep,
        ..ALL
    });
    let (difference, ours, theirs, _) = compared_pass(ready, warm, without);
    assert_eq!(difference, None);
    let Ok(outcome) = ours.answer else {
        panic!("the pass ends: {:?}", ours.answer)
    };
    assert_eq!(Ok(outcome), theirs.answer);
    assert_eq!(
        outcome.rfpll_corrected,
        crate::tracking::parameters::Updated::Unchanged
    );
    let with = {
        let mut log = JournalLog::new(ready());
        let _ran = pass(&mut log, warm, Decide::Fixed(ALL));
        places(&log).len()
    };
    let mut log = JournalLog::new(ready());
    let _ran = pass(&mut log, warm, without);
    assert!(places(&log).len() < with, "the RFPLL's accesses are gone");
}

/// The calibration's threshold the policy gives reaches the calibration:
/// against the state's own 30, a delta of 20 at the policy's 10 runs the
/// transmit branch, a delta of 35 at the policy's 40 does not.
#[test]
fn the_policy_s_calibration_threshold_decides_the_branch() {
    for (prepare, threshold, runs) in [
        (behind_20 as fn(&mut PhyState), 10, true),
        (behind_35, 40, false),
    ] {
        let mut log = JournalLog::new(ready());
        let ran = pass(&mut log, prepare, Decide::Vendor(threshold));
        let Ok(outcome) = ran.answer else {
            panic!("the pass ends: {:?}", ran.answer)
        };
        assert_eq!(
            outcome.calibration,
            CalibrationProgress {
                common: crate::tracking::parameters::CommonProgress::NotRun,
                transmit: if runs {
                    crate::tracking::parameters::Commit::Committed
                } else {
                    crate::tracking::parameters::Commit::NotRun
                },
            },
            "{threshold:?}"
        );
    }
}

fn behind_20(state: &mut PhyState) {
    transmit_behind(state, 20);
}

fn behind_35(state: &mut PhyState) {
    transmit_behind(state, 35);
}

/// A child that fails ends the pass with its own error, and no child
/// after it runs: the bus busy from the child's first command on, for the
/// RFPLL, the Wi-Fi I2C band and the temperature. The trace is the vendor
/// order's cut where that child failed, and the record's last site is the
/// child's where it keeps one.
#[test]
fn a_failed_child_ends_the_pass_with_its_error() {
    let (_, _, _, commands) = compared_pass(ready, warm, Decide::Fixed(ALL));
    for (child, site) in [
        (Child::Rfpll, None),
        (Child::WifiI2c, Some(WaitSite::TrackingField)),
        (Child::Temperature, Some(WaitSite::TrackingTemperature)),
    ] {
        let (_, first) = *commands
            .iter()
            .find(|(named, _)| *named == child)
            .expect("the child runs in the whole pass");
        let (difference, ours, theirs, _) =
            compared_pass(|| stuck_from(first), warm, Decide::Fixed(ALL));
        assert_eq!(
            theirs.answer,
            Err(child),
            "the vendor order fails at {child:?}"
        );
        assert_eq!(difference, None, "{child:?}: the trace cut where it failed");
        assert_eq!(
            ours.answer,
            Err(crate::fault::PhyFault),
            "{child:?}: {:?}",
            ours.answer
        );
        if let Some(site) = site {
            assert_eq!(
                ours.state.record().last().map(|last| last.site),
                Some(site),
                "{child:?}"
            );
        }
    }
}

/// A decision that names no branch writes nothing but the measurement and
/// the band's change: the trace is the temperature's read and the Wi-Fi
/// PHY-I2C band alone, and no grant is asked.
#[test]
fn a_decision_that_names_no_branch_writes_nothing() {
    let mut ours = None;
    let difference = oer_portable_machine_model::compare_runs(
        ready,
        |log| ours = Some(pass(log, warm, Decide::Fixed(NONE))),
        |log| {
            let _ran = over(log, warm, async |timer, hardware, _grant, state| {
                let temperature = crate::analog::temperature::temperature(
                    timer,
                    hardware,
                    state.record_mut(),
                    WaitSite::TrackingTemperature,
                )
                .expect("the temperature is read");
                state.apply_temperature_outcome(temperature);
                crate::tracking::i2c::track(timer, hardware, state).expect("the I2C band ends");
            });
        },
    );
    assert_eq!(difference, None);
    let Some(ran) = ours else {
        panic!("the pass ran")
    };
    let Ok(outcome) = ran.answer else {
        panic!("the pass ends: {:?}", ran.answer)
    };
    assert_eq!(
        outcome.rfpll_corrected,
        crate::tracking::parameters::Updated::Unchanged
    );
    assert_eq!(
        outcome.tx_power.wifi,
        crate::tracking::parameters::Updated::Unchanged
    );
    assert_eq!(outcome.calibration, CalibrationProgress::default());
    assert!(ran.edges.is_empty());
}

/// A child's failure ends the pass with it: the calibration's RX gain
/// stopped (the record's last site is the RX gain's), the pass's error is
/// the calibration's.
#[test]
fn a_failed_child_ends_the_pass_with_the_calibration_s_error() {
    let mut log = JournalLog::new(models(|devices| {
        devices.fe.estimator = Estimator::new(EstimatorScript {
            ready: Readiness::For(0),
            beside: 0,
            activity: Activity::First(0),
            accumulators: Accumulators::Constant([0, 0, 0x40]),
            signal: Signal::Constant([0; 4]),
        });
    }));
    let ran = pass(&mut log, warm, Decide::Fixed(ALL));
    assert_eq!(ran.answer, Err(crate::fault::PhyFault));
    assert_eq!(
        ran.state.record().last_cause(),
        Some((WaitSite::RxGain, Cause::EstimatorReady))
    );
}

/// A decision without the RFPLL and the calibration runs neither: the
/// trace is the measurement and the order's other children, the outcome names neither, and the
/// one grant asked is the TX power's around its gain publication
/// (`phy_wifi_set_tx_gain_new`), requested then released.
#[test]
fn a_disabled_child_does_not_run() {
    let disabled = Decide::Fixed(TrackingDecision {
        rfpll: Branch::Keep,
        common: Common::Keep,
        transmit: Branch::Keep,
        ..ALL
    });
    let mut ours = None;
    let difference = oer_portable_machine_model::compare_runs(
        ready,
        |log| ours = Some(pass(log, warm, disabled)),
        |log| {
            let _ran = over(log, warm, async |timer, hardware, grant, state| {
                let temperature = crate::analog::temperature::temperature(
                    timer,
                    hardware,
                    state.record_mut(),
                    WaitSite::TrackingTemperature,
                )
                .expect("the temperature is read");
                state.apply_temperature_outcome(temperature);
                crate::tracking::i2c::track(timer, hardware, state).expect("the I2C band ends");
                crate::target_port::tracking::tx_power::<_, _, _>(
                    timer,
                    hardware,
                    grant,
                    state,
                    TUNED,
                    Branch::Run,
                );
            });
        },
    );
    assert_eq!(difference, None);
    let Some(ran) = ours else {
        panic!("the pass ran")
    };
    let Ok(outcome) = ran.answer else {
        panic!("the pass ends: {:?}", ran.answer)
    };
    assert_eq!(
        outcome.rfpll_corrected,
        crate::tracking::parameters::Updated::Unchanged
    );
    assert_eq!(outcome.calibration, CalibrationProgress::default());
    assert_eq!(
        outcome.tx_power.wifi,
        crate::tracking::parameters::Updated::Updated
    );
    let [(true, _), (false, _)] = ran.edges[..] else {
        panic!("the TX power's one grant, released: {:?}", ran.edges)
    };
}

/// A state whose temperature has moved 60 degrees from the TX power's
/// last tracking: its gain base is recomputed and differs from the one
/// published.
fn power_due(state: &mut PhyState) {
    fresh(state);
    state.apply_temperature_outcome(at(60));
}

/// The gain base the TX power's decision gives over `state`.
fn power_gain_base(state: &PhyState) -> crate::tx::gain::GainBase {
    crate::tracking::power::decide_tx_power_tracking(
        state.tx_power_tracking_parameters(),
        Branch::Run,
    )
    .gain_base
}

/// `phy_txpwr_cal_track_new` for Wi-Fi written out as HAL operations: the
/// BBPLL calibration on; `phy_wifi_set_tx_gain_new`'s grant, force, the 32
/// records of Wi-Fi's bank from the table memory's base, release and
/// grant released; the BBPLL calibration off (SOURCE: libphy, Blobray
/// `function-records`, pin `esp32s31/libphy`).
fn vendor_tx_power<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    grant: &mut Grant<'_, A>,
    state: &PhyState,
    gain_base: crate::tx::gain::GainBase,
) {
    use oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry;
    use oer_soc_espressif_esp32s31_hal::types::PhyBbpllCalibration;
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
        .set_bbpll_calibration(PhyBbpllCalibration::Enabled);
    grant.request();
    crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Hold);
    let base =
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware).table_base_index();
    let mut generator = state.tracking_gain_generator(TUNED.frequency, gain_base);
    for entry in oer_portable_values_bounded::Index::<32>::every() {
        let gain = crate::channel::next_wifi_tx_gain(&mut generator);
        let (seed, config) = state.tracking_gain_seed(gain.baseband);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(hardware).write_gain_entry(
            PhyGainMemoryEntry::transmit(
                base.after(entry.widen()),
                oer_ip_espressif_fe_block::pbus_memory::TransmitGain {
                    radio: gain.radio,
                    baseband: gain.baseband.word(),
                    digital: gain.digital,
                },
                seed.codes(),
                config,
            ),
        );
    }
    crate::analog::pbus::force_txrx::<_>(timer, hardware, ForceTxRx::Release);
    grant.release();
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
        .set_bbpll_calibration(PhyBbpllCalibration::Disabled);
}

/// The TX power's whole trace is the vendor's order written out, the
/// grant's two edges where that order puts them, and the new gain base
/// with the temperature it was recomputed at written into the state.
#[test]
fn the_tx_power_publishes_wifi_gain_in_the_vendor_order() {
    let mut ours = None;
    let mut vendor = None;
    let difference = oer_portable_machine_model::compare_runs(
        ready,
        |log| {
            ours = Some(over(
                log,
                power_due,
                async |timer, hardware, grant, state| {
                    crate::target_port::tracking::tx_power::<_, _, _>(
                        timer,
                        hardware,
                        grant,
                        state,
                        TUNED,
                        Branch::Run,
                    )
                },
            ));
        },
        |log| {
            vendor = Some(over(
                log,
                power_due,
                async |timer, hardware, grant, state| {
                    let gain_base = power_gain_base(state);
                    vendor_tx_power(timer, hardware, grant, state, gain_base);
                    gain_base
                },
            ));
        },
    );
    assert_eq!(difference, None);
    let (Some(ours), Some(vendor)) = (ours, vendor) else {
        panic!("both ran")
    };
    assert_eq!(ours.answer, crate::tracking::parameters::Updated::Updated);
    assert_eq!(ours.edges, vendor.edges);
    assert_eq!(ours.edges.len(), 2);
    let gain_base = vendor.answer;
    assert_ne!(
        gain_base,
        crate::tx::gain::GainBase::ZERO,
        "the published base was 0: a change"
    );
    let parameters = ours.state.tx_power_tracking_parameters();
    assert_eq!(parameters.wifi_gain_base, gain_base);
    assert_eq!(parameters.previous_tracking_gain_base, gain_base);
    assert_eq!(
        parameters.previous_tracking_temperature,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(
            60
        )
    );
}

/// A gain base the decision keeps is no work: the second pass at the same
/// temperature reaches no hardware and asks no grant.
#[test]
fn an_unchanged_gain_base_touches_no_hardware() {
    let ran = over(
        &mut JournalLog::new(ready()),
        power_due,
        async |timer, hardware, grant, state| {
            let first = crate::target_port::tracking::tx_power::<_, _, _>(
                timer,
                hardware,
                grant,
                state,
                TUNED,
                Branch::Run,
            );
            let accesses = grant.log.accesses().len();
            let second = crate::target_port::tracking::tx_power::<_, _, _>(
                timer,
                hardware,
                grant,
                state,
                TUNED,
                Branch::Run,
            );
            (first, second, grant.log.accesses().len() - accesses)
        },
    );
    assert_eq!(
        ran.answer,
        (
            crate::tracking::parameters::Updated::Updated,
            crate::tracking::parameters::Updated::Unchanged,
            0
        )
    );
    assert_eq!(ran.edges.len(), 2, "the first pass's grant alone");
}

/// The RFPLL's analog bytes of a correction: the lock seen at once, the
/// calibrated capacitor 100, and a search that accepts 100, 97 and 101,
/// so the selected code is 99, one below.
fn correcting(address: crate::analog::i2c::Address, earlier: u32) -> Option<u8> {
    crate::analog::rfpll::journal_tests::Synthesizer {
        lock: crate::analog::rfpll::journal_tests::Lock::SeenAt(0),
        calibrated: 100,
        statuses: &[0, 1, 2, 0, 1, 0, 2, 2],
        then: 3,
    }
    .byte(address, earlier)
}

type RfpllSpace = crate::analog::rfpll::journal_tests::CountedSpace<
    fn(crate::analog::i2c::Address, u32) -> Option<u8>,
>;

/// The models of an RFPLL correction: the analog hosts as `script` says
/// over [`correcting`]'s bytes, PBUS idle, the baseband enabled, every
/// other word (the frequency memory among them) as written.
fn rfpll_models(script: HostScript) -> PhyDevices<FromFacts, RfpllSpace> {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            script,
            crate::analog::rfpll::journal_tests::CountedSpace::new(
                correcting as fn(crate::analog::i2c::Address, u32) -> Option<u8>,
            ),
        ),
        FromFacts,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices
}

fn rfpll_ready() -> PhyDevices<FromFacts, RfpllSpace> {
    rfpll_models(HostScript::Idle(HostIdle::AtFirstRead))
}

/// A state tuned to [`TUNED`] at 40 degrees, the RFPLL's reference at 0.
fn rfpll_due(state: &mut PhyState) {
    fresh(state);
    state.apply_temperature_outcome(at(40));
}

/// `phy_rfpll_cap_track_new` → `phy_rfpll_cap_correct_track` written out
/// (SOURCE: libphy, Blobray `function-records`, pin `esp32s31/libphy`):
/// the grant; `phy_dis_hw_set_freq_new` (the calibration mode, 2 µs, the
/// number word read; its read of the MAC's counter left out); `phy_rfpll_cap_init_cal_track` (its own order is
/// `analog::rfpll`'s tests'); for a non-zero delta
/// `phy_pll_cap_mem_update`; `phy_en_hw_set_freq_new`; the grant
/// released. The search's delta, or its fault after the two take-downs.
fn vendor_rfpll<A: Answers>(
    timer: &oer_portable_machine_model::JournalLog<A>,
    hardware: &mut Hardware<'_, '_, A>,
    grant: &mut Grant<'_, A>,
    state: &mut PhyState,
) -> Result<i16, crate::fault::PhyFault> {
    grant.request();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .set_baseband_mode(BasebandMode::Calibration);
    crate::wait::short_settle(timer, crate::wait::SETTLE_TWO_MICROS);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .observe_software_frequency_boundary();
    let search = crate::analog::rfpll::track_cap::<_>(
        timer,
        hardware,
        state.record_mut(),
        WaitSite::TrackingRfpll,
    );
    if let Ok(search) = search
        && search.correction().delta() != 0
    {
        let _memory = crate::analog::frequency::cap_memory(
            hardware,
            crate::analog::frequency::PhyFrequencyCapMemoryRequest {
                correction: search.correction(),
                current: TUNED.frequency,
            },
        );
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .set_baseband_mode(BasebandMode::Idle);
    grant.release();
    search.map(|search| search.correction().delta())
}

/// The RFPLL's correction is the vendor's order written out, the grant's
/// two edges where that order puts them, the frequency memory corrected by
/// the search's delta, and the temperature it ran at the RFPLL's new
/// reference.
#[test]
fn the_rfpll_corrects_in_the_vendor_order() {
    use oer_portable_time_contracts_clock::Clock;
    let mut ours = None;
    let mut vendor = None;
    let difference = oer_portable_machine_model::compare_runs(
        rfpll_ready,
        |log| {
            ours = Some(over(
                log,
                rfpll_due,
                async |timer, hardware, grant, state| {
                    let answer = crate::target_port::tracking::rfpll::<_, _, _>(
                        timer,
                        hardware,
                        grant,
                        state,
                        TUNED,
                        Branch::Run,
                    );
                    (answer, timer.now())
                },
            ));
        },
        |log| {
            vendor = Some(over(
                log,
                rfpll_due,
                async |timer, hardware, grant, state| {
                    (vendor_rfpll(timer, hardware, grant, state), timer.now())
                },
            ));
        },
    );
    assert_eq!(difference, None);
    let (Some(ours), Some(vendor)) = (ours, vendor) else {
        panic!("both ran")
    };
    let ((answer, ended), (delta, vendor_ended)) = (ours.answer, vendor.answer);
    assert_eq!(answer, Ok(crate::tracking::parameters::Updated::Updated));
    // The settles too: the journal holds no time, the run's end does.
    assert_eq!(ended, vendor_ended);
    assert_eq!(ours.edges, vendor.edges);
    assert_eq!(ours.edges.len(), 2);
    assert_eq!(delta, Ok(-1), "the memory's correction ran");
    assert_eq!(
        ours.state
            .rfpll_tracking_request(TUNED)
            .reference_temperature,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(
            40
        )
    );
    assert_eq!(*ours.state.record(), crate::record::PhyRecord::CLEAN);
}

/// A temperature within the threshold of the reference is no work: the
/// RFPLL reaches no hardware, asks no grant and keeps its reference.
#[test]
fn an_rfpll_not_due_touches_no_hardware() {
    let ran = over(
        &mut JournalLog::new(rfpll_ready()),
        |state| {
            fresh(state);
            state.apply_temperature_outcome(at(29));
        },
        async |timer, hardware, grant, state| {
            let accesses = grant.log.accesses().len();
            let answer = crate::target_port::tracking::rfpll::<_, _, _>(
                timer,
                hardware,
                grant,
                state,
                TUNED,
                Branch::Keep,
            );
            (answer, grant.log.accesses().len() - accesses)
        },
    );
    assert_eq!(
        ran.answer,
        (Ok(crate::tracking::parameters::Updated::Unchanged), 0)
    );
    assert_eq!(ran.edges, []);
    assert_eq!(
        ran.state
            .rfpll_tracking_request(TUNED)
            .reference_temperature,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(
            0
        )
    );
}

/// A bus wait that runs out in the search ends the RFPLL with the bus's
/// fault after the take-downs, the hardware frequency control's and then
/// the grant's, as the vendor's order with the search failed; the record
/// names the RFPLL's site and the reference stays the one before.
#[test]
fn a_failed_search_ends_in_the_rfpll_s_take_downs() {
    let stuck = || rfpll_models(HostScript::StuckFrom(0));
    let mut ours = None;
    let mut vendor = None;
    let difference = oer_portable_machine_model::compare_runs(
        stuck,
        |log| {
            ours = Some(over(
                log,
                rfpll_due,
                async |timer, hardware, grant, state| {
                    crate::target_port::tracking::rfpll::<_, _, _>(
                        timer,
                        hardware,
                        grant,
                        state,
                        TUNED,
                        Branch::Run,
                    )
                },
            ));
        },
        |log| {
            vendor = Some(over(
                log,
                rfpll_due,
                async |timer, hardware, grant, state| vendor_rfpll(timer, hardware, grant, state),
            ));
        },
    );
    assert_eq!(difference, None);
    let (Some(ours), Some(vendor)) = (ours, vendor) else {
        panic!("both ran")
    };
    assert_eq!(vendor.answer, Err(crate::fault::PhyFault));
    assert_eq!(ours.answer, Err(PhyFault));
    assert_eq!(ours.edges, vendor.edges);
    let [(true, _), (false, _)] = ours.edges[..] else {
        panic!("the grant asked and released: {:?}", ours.edges)
    };
    assert_eq!(
        ours.state.record().last_cause(),
        Some((WaitSite::TrackingRfpll, crate::record::Cause::AnalogBus))
    );
    assert_eq!(
        ours.state
            .rfpll_tracking_request(TUNED)
            .reference_temperature,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(
            0
        )
    );
}

/// The RFPLL's analog bytes of a search that accepts no candidate: the
/// selected code is the initial one read first, the delta zero.
fn unchanged(address: crate::analog::i2c::Address, earlier: u32) -> Option<u8> {
    crate::analog::rfpll::journal_tests::Synthesizer::SHORT.byte(address, earlier)
}

/// A search that selects the code it read first corrects nothing: the
/// frequency memory is neither read nor written, the trace is the vendor
/// order's without `phy_pll_cap_mem_update`, and the reference still
/// becomes the temperature (the correction ran).
#[test]
fn a_zero_delta_writes_nothing_into_the_frequency_memory() {
    let make = || {
        let mut devices = PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AtFirstRead),
                crate::analog::rfpll::journal_tests::CountedSpace::new(
                    unchanged as fn(crate::analog::i2c::Address, u32) -> Option<u8>,
                ),
            ),
            FromFacts,
        );
        devices.fe.frequency =
            FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
        devices
    };
    let mut ours = None;
    let mut vendor = None;
    let difference = oer_portable_machine_model::compare_runs(
        make,
        |log| {
            ours = Some(over(
                log,
                rfpll_due,
                async |timer, hardware, grant, state| {
                    crate::target_port::tracking::rfpll::<_, _, _>(
                        timer,
                        hardware,
                        grant,
                        state,
                        TUNED,
                        Branch::Run,
                    )
                },
            ));
        },
        |log| {
            vendor = Some(over(
                log,
                rfpll_due,
                async |timer, hardware, grant, state| vendor_rfpll(timer, hardware, grant, state),
            ));
        },
    );
    assert_eq!(difference, None);
    let (Some(ours), Some(vendor)) = (ours, vendor) else {
        panic!("both ran")
    };
    assert_eq!(vendor.answer, Ok(0), "the search selected the code it read");
    assert_eq!(
        ours.answer,
        Ok(crate::tracking::parameters::Updated::Updated)
    );
    assert_eq!(ours.edges, vendor.edges);
    assert_eq!(
        ours.state
            .rfpll_tracking_request(TUNED)
            .reference_temperature,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(
            40
        )
    );
}

// A pass, whole.

/// The grant over nothing: these tests ask what a pass ran, not
/// its edges.
struct Free;

impl PhyGrantProtectPort for Free {
    type Protected<'a> = ();

    fn protect(&mut self) {}
}

/// The outcome of the pass decided as `how` says, on the state's temperature, from a new state
/// `prepare` set. Every status of the RFPLL's search reads 0, so both its directions run their
/// thirty samples, and the table frequency is ready at its last one.
fn passed(
    prepare: impl FnOnce(&mut PhyState),
    how: Decide,
) -> crate::tracking::parameters::PhyParamTrackingOutcome {
    let log = JournalLog::new(models(|devices| {
        devices.fe.frequency = FrequencySynthesizer::with_readiness(
            0,
            FrequencyReadiness::After(crate::analog::rfpll::FREQUENCY_READY.samples() - 1),
        );
    }));
    let log = &log;
    let mut state = PhyState::new(PhyConfig::production());
    prepare(&mut state);
    let decided = decided(&state, Measured::new(temperature_of(&state)), how);
    with_sensed_hardware(log, |hardware| {
        crate::target_port::pass::pass::<_, _, _, _>(
            &crate::journal_runs::RunCounter::new(log),
            hardware,
            &mut Free,
            &mut NoopPhyObserver,
            &mut state,
            TUNED,
            decided,
        )
    })
    .expect("the pass ends")
}

/// Each child of the light pass ran: the RFPLL corrected, the band
/// changed, the TX power published.
fn every_child(outcome: crate::tracking::parameters::PhyParamTrackingOutcome) {
    assert_eq!(
        outcome.rfpll_corrected,
        crate::tracking::parameters::Updated::Updated,
        "{outcome:?}"
    );
    assert_eq!(
        outcome.wifi_i2c_changed,
        crate::tracking::parameters::Updated::Updated,
        "{outcome:?}"
    );
    assert_eq!(
        outcome.tx_power.wifi,
        crate::tracking::parameters::Updated::Updated,
        "{outcome:?}"
    );
}

/// A pass at [`warm`]'s 60 degrees runs the calibration branches that are due and no other,
/// behind the light pass's children.
#[test]
fn a_pass_runs_the_calibration_branches_that_are_due() {
    use crate::tracking::parameters::{Commit, CommonProgress};
    let committed = CommonProgress::Committed { heard: None };
    let none = Decide::Fixed(TrackingDecision {
        common: Common::Keep,
        transmit: Branch::Keep,
        ..ALL
    });
    let progress = |common, transmit| CalibrationProgress { common, transmit };
    let only_common = |state: &mut PhyState| {
        warm(state);
        state.commit_transmit_reference(temperature_of(state));
    };
    let only_transmit = |state: &mut PhyState| {
        warm(state);
        state.commit_common_reference(temperature_of(state));
    };
    for (outcome, due) in [
        (passed(warm, none), CalibrationProgress::default()),
        (
            passed(only_common, Decide::Vendor(THRESHOLD)),
            progress(committed, Commit::NotRun),
        ),
        (
            passed(only_transmit, Decide::Vendor(THRESHOLD)),
            progress(CommonProgress::NotRun, Commit::Committed),
        ),
        (
            passed(warm, Decide::Fixed(ALL)),
            progress(committed, Commit::Committed),
        ),
    ] {
        every_child(outcome);
        assert_eq!(outcome.calibration, due);
    }
}

/// The common branch told to keep the codes of a busy channel: the D-codes are new, the RX gain's tables and the
/// branch's reference are as they were, so the next pass finds it due; told to go on, or over a quiet channel, it
/// calibrates. The channel's restore and the levels' ends are the same in all.
#[test]
fn a_common_branch_kept_for_a_busy_channel_stays_due() {
    use crate::calibration::estimator::WholeDb;
    use crate::tracking::parameters::CommonProgress;
    let common = |busy| {
        Decide::Fixed(TrackingDecision {
            common: Common::Run(busy),
            ..NONE
        })
    };
    let loud = || {
        models(|devices| {
            devices.fe.estimator = Estimator::new(EstimatorScript {
                ready: Readiness::After(0),
                beside: 0,
                activity: Activity::First(0),
                accumulators: Accumulators::Constant([0, 0, 0x7fff_ffff]),
                signal: Signal::Constant([0; 4]),
            });
        })
    };
    let made = |make: &dyn Fn() -> PhyDevices<FromFacts>, busy| {
        let ran = pass(&mut JournalLog::new(make()), warm, common(busy));
        let outcome = ran.answer.expect("the pass ends");
        (
            outcome.calibration.common,
            results(&ran.state),
            ran.edges.len(),
        )
    };
    let (kept, after, edges) = made(&loud, Busy::Keep);
    let CommonProgress::Kept { heard } = kept else {
        panic!("{kept:?}")
    };
    assert!(heard > WholeDb::new(20));
    let (gone_on, calibrated, whole) = made(&loud, Busy::GoOn);
    assert_eq!(gone_on, CommonProgress::Committed { heard: None });
    let (quiet, _, _) = made(&ready, Busy::Keep);
    assert!(matches!(
        quiet,
        CommonProgress::Committed { heard: Some(_) }
    ));
    let mut before = PhyState::new(PhyConfig::production());
    warm(&mut before);
    assert_eq!(after.0[1], before.calibration_references()[1]);
    assert_ne!(calibrated.0[1], after.0[1]);
    assert_eq!(after.3, before.rx_gain_tables());
    assert_eq!(after.1, calibrated.1, "the D-codes are new in both");
    assert_ne!(after.1, before.tx_results().dcode());
    assert_eq!(edges, whole);
}
