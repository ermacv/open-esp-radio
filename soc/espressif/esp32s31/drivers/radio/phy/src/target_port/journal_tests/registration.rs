//! `register_chipv7_phy`'s procedure on the journal over the devices'
//! models: it ends done, and each way out takes down the levels it is
//! inside of, in the reverse of their set-up, and none it did not reach.

use oer_ip_espressif_fe_block::registers::frequency_control::HardwareFrequencyDisable as PhyFrequencyControl;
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
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Access, Direction, JournalLog, RunDuration};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::analog_i2c;
use oer_soc_espressif_esp32s31_hal::analog_i2c::Host;
use oer_soc_espressif_esp32s31_hal::radio::owner::SensedHardware;
use oer_soc_espressif_esp32s31_hal::types::PhyBbpllCalibration;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogAsWritten;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogMaster;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::HostScript;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_radio::with_sensed_hardware;
use std::vec::Vec;

use super::state::leaves;
use super::{Devices, SdmStable};
use crate::{
    PhyConfig, PhyState,
    analog::pbus::{ForceTxRx, force_txrx},
    fault::PhyFault,
    target_port::NoopPhyObserver,
};

type Hardware<'a, 'b, A> = SensedHardware<
    'a,
    JournalPlaces<'b, A, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::clocks::WithCalibration,
>;

/// The SAR's sample moving.
pub(super) const SAR: SarScript = SarScript {
    ready: Conversion::After(0),
    samples: Samples::Cycling {
        base: 0x0f0,
        step: 37,
        period: 211,
    },
};

/// The TX DC's comparators cycling.
pub(super) const TX_DC: TxDcScript = TxDcScript {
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
};

/// The estimator ready with a steady signal.
pub(super) const ESTIMATOR: EstimatorScript = EstimatorScript {
    ready: Readiness::After(0),
    beside: 0,
    activity: Activity::First(0),
    accumulators: Accumulators::Constant([0, 0, 0x0080_0000]),
    signal: Signal::Constant([0x10, 0x10, 0x10, 0x10]),
};

/// The models of a whole registration, the analog hosts as `hosts` says:
/// every wait over at its first read, the SAR's sample moving, the TX DC's
/// comparators cycling, the estimator ready with a steady signal (made up
/// for a test).
pub(super) fn models(hosts: HostIdle) -> Devices {
    models_of(HostScript::Idle(hosts))
}

/// [`models`] with the analog hosts as `hosts` says.
pub(super) fn models_of(hosts: HostScript) -> Devices {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            hosts,
            SdmStable(AnalogAsWritten::behind_the_sensor_s_power_on()),
        ),
        FromFacts,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.sar = Sar::new(SAR);
    devices.fe.tx_dc = TxDcMeasurement::new(TX_DC);
    devices.fe.estimator = Estimator::new(ESTIMATOR);
    devices
}

/// Where an access went, and which way.
type Place = (oer_portable_machine_model::Place, Direction);

/// The registration over `log`'s models, from a new state: its answer and
/// the places of its accesses.
fn registered(devices: Devices) -> (Result<(), PhyFault>, Vec<Place>, crate::record::PhyRecord) {
    let (answer, accesses, record) = registered_accesses(devices);
    let places = accesses
        .iter()
        .map(|access| (access.place(), access.direction))
        .collect();
    (answer, places, record)
}

/// The registration over `devices`, from a new state: its answer and its
/// accesses, their values with them.
pub(super) fn registered_accesses(
    devices: Devices,
) -> (
    Result<(), PhyFault>,
    Vec<oer_portable_machine_model::Access>,
    crate::record::PhyRecord,
) {
    let log = JournalLog::new(devices);
    let log = &log;
    let mut state = PhyState::new(PhyConfig::production());
    let answer = with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, Devices>| {
        super::run(crate::target_port::register_state::<_, _>(
            log,
            hardware,
            &mut state,
            NoopPhyObserver,
        ))
    });
    let accesses = log.accesses();
    // Whatever its end, the levels it entered are down by their values: the force released and the
    // frequency the hardware's, and past the prelude the BBPLL calibration and its clock off.
    leaves(log, || {
        with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, Devices>| {
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
                .set_hardware_control(PhyFrequencyControl::Hardware);
            force_txrx::<_>(log, hardware, ForceTxRx::Release);
            if state.record().last().map(|last| last.site)
                != Some(crate::record::WaitSite::RegistrationMasterReset)
            {
                oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
                    .set_bbpll_calibration(PhyBbpllCalibration::Disabled);
                oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
                    .disable_calibration_clock();
            }
        })
    });
    // A registration that ends done answers the channel its channel step
    // tuned: the registration's.
    let answer = answer.map(|channel| {
        assert_eq!(channel, crate::channel::REGISTRATION_CHANNEL);
    });
    (answer, accesses, *state.record())
}

/// The places of `writes`' accesses on a journal of its own.
fn places_of(writes: impl FnOnce(&mut Hardware<'_, '_, Devices>)) -> Vec<Place> {
    let log = JournalLog::new(models(HostIdle::AtFirstRead));
    let log = &log;
    with_sensed_hardware(log, writes);
    log.accesses()
        .iter()
        .map(|access| (access.place(), access.direction))
        .collect()
}

/// The force's level's take-down: the hardware frequency control, the
/// force's release.
fn force_down() -> Vec<Place> {
    let log = JournalLog::new(models(HostIdle::AtFirstRead));
    let log = &log;
    with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, Devices>| {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
            .set_hardware_control(PhyFrequencyControl::Hardware);
        force_txrx::<_>(log, hardware, ForceTxRx::Release);
    });
    log.accesses()
        .iter()
        .map(|access| (access.place(), access.direction))
        .collect()
}

/// The BBPLL calibration's take-down.
fn bbpll_down() -> Vec<Place> {
    places_of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
            .set_bbpll_calibration(PhyBbpllCalibration::Disabled);
    })
}

/// The calibration clock's take-down.
fn clock_down() -> Vec<Place> {
    places_of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
            .disable_calibration_clock()
    })
}

/// `places` ends with `tail`.
fn ends_with(places: &[Place], tail: &[Place]) -> bool {
    places.len() >= tail.len() && places[places.len() - tail.len()..] == *tail
}

/// `places` holds `part` somewhere, its accesses in a row.
fn holds(places: &[Place], part: &[Place]) -> bool {
    !part.is_empty() && places.windows(part.len()).any(|window| window == part)
}

/// On the models the registration ends done, and its last accesses are the
/// BBPLL calibration's take-down, the final read, then the force's level's
/// take-down, as the vendor's parent ends.
#[test]
fn the_registration_ends_done_and_its_tail_is_the_vendor_s() {
    let (answer, places, _) = registered(models(HostIdle::AtFirstRead));
    assert_eq!(answer, Ok(()));
    assert!(ends_with(&places, &force_down()));
    let before = &places[..places.len() - force_down().len()];
    assert!(holds(before, &bbpll_down()));
    assert!(holds(before, &clock_down()));
}

/// A master that stays busy after its reset ends the registration in the
/// prelude: the force's level is taken down, and neither the calibration
/// clock nor the BBPLL calibration, which it did not reach, is written.
#[test]
fn a_busy_master_ends_the_prelude_with_the_force_s_take_down_alone() {
    let (answer, places, record) = registered(models(HostIdle::Never));
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((
            crate::record::WaitSite::RegistrationMasterReset,
            crate::record::Transaction::MasterReset(Host::Host0)
        ))
    );
    assert!(ends_with(&places, &force_down()));
    assert!(!holds(&places, &clock_down()));
    assert!(!holds(&places, &bbpll_down()));
}

/// A fault of `phy_rf_init` (its PBUS clear's force test never ends) takes
/// down the calibration clock, then the BBPLL calibration, then the
/// force's level, in that order at the end.
#[test]
fn a_fault_of_the_rf_init_takes_down_the_three_levels_in_order() {
    let mut devices = models(HostIdle::AtFirstRead);
    devices.fe.pbus = oer_soc_espressif_esp32s31_testing_models::phy::devices::pbus_of(
        PbusScript::Idle(HostIdle::NeverAfterCommand),
    );
    let (answer, places, record) = registered(devices);
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(
        record.last_cause(),
        Some((
            crate::record::WaitSite::ColdPbusClear,
            crate::record::Cause::Pbus
        ))
    );
    let tail: Vec<Place> = [clock_down(), bbpll_down(), force_down()].concat();
    assert!(ends_with(&places, &tail));
}

/// The registration's own steps written out, each child a procedure with a test of its own: the
/// frequency's preparation and TX/RX forced off, the frequency's module reset and its control
/// taken, 2 µs, each master sampled, the crystal's tick, the RF init, the calibration clock around
/// the baseband, the temperature, the BBPLL calibration off, the final read, the control given
/// back and TX/RX released.
///
/// SOURCE: BLOB_LIBPHY_REGISTER_CHIPV7_PHY.
#[test]
fn the_registration_s_steps_are_the_vendor_s_in_its_order() {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::{prelude, registers::analog_master},
        types::PhyWifiEnable,
    };
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as bus;
    let vendor = |log: &JournalLog<Devices>, hardware: &mut Hardware<'_, '_, Devices>| {
        let mut state = PhyState::new(PhyConfig::production());
        oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(hardware)
            .set_wifi(PhyWifiEnable::Disabled);
        force_txrx::<_>(log, hardware, ForceTxRx::Hold);
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware).reset_module();
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
            .set_hardware_control(PhyFrequencyControl::Software);
        crate::journal_runs::settle(log, Duration::from_micros(2));
        for host in [Host::Host0, Host::Host1] {
            assert!(
                !oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware).is_busy(host)
            );
        }
        prelude::configure_fixed_xtal_40mhz(hardware);
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
            .enable_calibration_clock();
        super::run(crate::target_port::rf_init::rf_init::<_, _>(
            log, hardware, &mut state,
        ))
        .expect("the RF init ends");
        crate::target_port::baseband::baseband::<_, _, _>(
            log,
            hardware,
            &mut NoopPhyObserver,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        )
        .expect("the baseband ends");
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
            .disable_calibration_clock();
        let mut record = crate::record::PhyRecord::CLEAN;
        crate::analog::temperature::temperature(
            log,
            hardware,
            &mut record,
            crate::record::WaitSite::RegistrationTemperature,
        )
        .expect("the temperature is read");
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
            .set_bbpll_calibration(PhyBbpllCalibration::Disabled);
        bus::read_byte(
            analog_master(hardware),
            bus::routed(analog_i2c::sdm::update_enable::UPDATE_ENABLE.address())
                .expect("a host serves the block"),
            crate::journal_runs::poll(log, Duration::from_micros(20)),
        )
        .expect("the host idles");
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
            .set_hardware_control(PhyFrequencyControl::Hardware);
        force_txrx::<_>(log, hardware, ForceTxRx::Release);
    };
    let on = |log: &mut JournalLog<Devices>,
              body: &dyn Fn(&JournalLog<Devices>, &mut Hardware<'_, '_, Devices>)| {
        let log = &*log;
        with_sensed_hardware(log, |hardware| body(log, hardware));
    };
    let difference = oer_portable_machine_model::compare_runs(
        || models(HostIdle::AtFirstRead),
        |log| {
            on(log, &|log, hardware| {
                let mut state = PhyState::new(PhyConfig::production());
                super::run(crate::target_port::register_state::<_, _>(
                    log,
                    hardware,
                    &mut state,
                    NoopPhyObserver,
                ))
                .expect("the registration ends");
            });
        },
        |log| on(log, &vendor),
    );
    assert_eq!(difference, None);
}

/// The windows of `places` that are `part`.
fn count(places: &[Place], part: &[Place]) -> usize {
    places
        .windows(part.len())
        .filter(|window| *window == part)
        .count()
}

/// A master busy at its first sample is pulsed and waited for: the
/// registration ends done, and its journal holds one pulse of a host's
/// reset more than the journal of masters idle at once.
#[test]
fn a_busy_master_is_pulsed_and_waited_for() {
    let (answer, busy, _) = registered(models(HostIdle::After(
        oer_portable_time_values::Duration::from_micros(500),
    )));
    assert_eq!(answer, Ok(()));
    let (_, idle, _) = registered(models(HostIdle::AtFirstRead));
    let pulse = places_of(|hardware| {
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
            .pulse_master_reset(Host::Host0)
    });
    assert!(count(&busy, &pulse) > count(&idle, &pulse));
}

/// A host that an earlier use left busy is in the record though its pulse frees it, and no wait of the record
/// ran out; an idle master leaves nothing there.
#[test]
fn a_master_found_busy_is_kept_though_its_pulse_frees_it() {
    use crate::record::{BusyMaster, MasterFound, PhyRecord, WaitSite, Waits};
    let prelude = |idle| {
        let log = JournalLog::new(models(idle));
        let mut record = PhyRecord::CLEAN;
        let answer = with_sensed_hardware(&log, |hardware: &mut Hardware<'_, '_, Devices>| {
            crate::target_port::registration::before_calibration::<_, _>(
                &log,
                hardware,
                &mut record,
            )
        });
        (answer, record)
    };
    let busy = HostIdle::After(oer_portable_time_values::Duration::from_micros(50));
    let (answer, record) = prelude(busy);
    assert_eq!((answer, record.waits()), (Ok(()), Waits::Clean));
    let MasterFound::Busy { last, .. } = record.master() else {
        panic!("a host was busy")
    };
    assert_eq!(
        last,
        BusyMaster {
            site: WaitSite::RegistrationMasterReset,
            host: Host::Host0,
        }
    );
    assert_eq!(prelude(HostIdle::AtFirstRead), (Ok(()), PhyRecord::CLEAN));
}

/// The second master busy after its reset while the first is idle: the
/// prelude checks both hosts, and the registration ends there, naming
/// host 1, with the force's take-down alone.
#[test]
fn a_busy_second_master_ends_the_prelude_naming_it() {
    let (answer, places, record) = registered(models_of(HostScript::PerHost([
        HostIdle::AtFirstRead,
        HostIdle::Never,
    ])));
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((
            crate::record::WaitSite::RegistrationMasterReset,
            crate::record::Transaction::MasterReset(Host::Host1)
        ))
    );
    assert!(ends_with(&places, &force_down()));
    assert!(!holds(&places, &bbpll_down()));
}

/// The prelude over masters idle at once ends no sooner than two
/// microseconds after its start: the vendor's wait after the software
/// frequency control.
///
/// SOURCE: BLOB_LIBPHY_REGISTER_CHIPV7_PHY: `ets_delay_us(2)` after the
/// frequency control.
#[test]
fn the_prelude_ends_two_microseconds_after_its_start() {
    let log = JournalLog::new(models(HostIdle::AtFirstRead));
    let log = &log;
    let start = log.time().now();
    let mut record = crate::record::PhyRecord::CLEAN;
    let answer = with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, Devices>| {
        crate::target_port::registration::before_calibration::<_, _>(log, hardware, &mut record)
    });
    assert_eq!(answer, Ok(()));
    // The wait's settle reads the counter as it goes: at least its two
    // microseconds.
    assert!(log.time().now().saturating_duration_since(start) >= RunDuration::from_micros(2));
}

/// A master that stays busy after its pulse is given up on after a thousand samples, a
/// microsecond held before each and nothing after the last. The count and the hold are ours:
/// the ROM's `phy_i2c_master_reset` spins with no bound and no delay.
#[test]
fn a_busy_master_is_sampled_a_thousand_times_each_after_a_microsecond() {
    use oer_portable_machine_model::{Asked, Entry, RunDuration};
    let log = JournalLog::new(models(HostIdle::Never));
    let log = &log;
    let mut record = crate::record::PhyRecord::CLEAN;
    let answer = with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, Devices>| {
        crate::target_port::registration::before_calibration::<_, _>(log, hardware, &mut record)
    });
    assert_eq!(answer, Err(PhyFault));
    /// What the poll does, in its order.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Did {
        Held(RunDuration),
        Sampled,
    }
    let entries = log.entries();
    let pulse = entries
        .iter()
        .rposition(
            |entry| matches!(entry, Entry::Access(access) if access.direction == Direction::Write),
        )
        .expect("the master is pulsed");
    let polled: Vec<Did> = entries[pulse + 1..]
        .iter()
        .filter_map(|entry| match entry {
            Entry::Access(_) => Some(Did::Sampled),
            Entry::Asked(Asked::Hold(length)) => Some(Did::Held(*length)),
            _ => None,
        })
        .collect();
    let expected: Vec<Did> = (0..1_000)
        .flat_map(|_| [Did::Held(RunDuration::from_micros(1)), Did::Sampled])
        .collect();
    assert_eq!(polled.len(), expected.len());
    assert!(polled == expected, "a hold, then a sample, each time");
}

/// The value each write of one BBPLL calibration mode leaves, by place.
fn bbpll_writes(mode: PhyBbpllCalibration) -> Vec<Access> {
    bbpll_writes_behind(None, mode)
}

/// The same behind the store `found`.
fn bbpll_writes_behind(found: Option<&Access>, mode: PhyBbpllCalibration) -> Vec<Access> {
    let log = JournalLog::new(models(HostIdle::AtFirstRead));
    let log = &log;
    if let Some(store) = found {
        log.repeat(store);
    }
    let from = log.accesses().len();
    with_sensed_hardware(log, |hardware: &mut Hardware<'_, '_, Devices>| {
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
            .set_bbpll_calibration(mode);
    });
    log.accesses()
        .into_iter()
        .skip(from)
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// The BBPLL calibration's take-down writes its disabled mode: after a
/// registration that ends done, the bits by which the two modes differ
/// hold the disabled mode's in the last value written to their word.
#[test]
fn the_bbpll_calibration_is_left_disabled() {
    let (answer, accesses, _) = registered_accesses(models(HostIdle::AtFirstRead));
    assert_eq!(answer, Ok(()));
    let disabled = bbpll_writes(PhyBbpllCalibration::Disabled);
    let enabled = bbpll_writes(PhyBbpllCalibration::Enabled);
    assert_eq!(disabled.len(), enabled.len());
    let mut compared = 0;
    for (off, on) in disabled.iter().zip(&enabled) {
        if off.has_the_word_of(on) {
            continue;
        }
        compared += 1;
        let last = accesses
            .iter()
            .rfind(|access| access.direction == Direction::Write && access.place() == off.place())
            .expect("the registration writes it");
        // The disabled mode written over what stands there changes nothing, and the enabled one does.
        for (mode, stands) in [
            (PhyBbpllCalibration::Disabled, true),
            (PhyBbpllCalibration::Enabled, false),
        ] {
            let left = bbpll_writes_behind(Some(last), mode);
            let again = left.iter().rfind(|write| write.place() == last.place());
            assert_eq!(again == Some(last), stands, "{mode:?} over {last:?}");
        }
    }
    assert!(compared > 0, "the two modes differ in some bit");
}

/// The registration's last analog-bus read that never ends is the
/// radio's fault at its own site, the read's byte in the record: the bus
/// busy from the run's last command on.
#[test]
fn a_final_read_that_never_ends_is_recorded_at_its_site() {
    let stuck = |commands: usize| registered(models_of(HostScript::StuckFrom(commands)));
    // The fewest commands idle for which the registration completes: the
    // bus busy from the one before them stops its last.
    let mut done = 1_usize;
    while stuck(done).0.is_err() {
        done = done
            .checked_mul(2)
            .expect("the registration's commands are bounded");
    }
    let mut failed = done / 2;
    while done - failed > 1 {
        let middle = failed + (done - failed) / 2;
        if stuck(middle).0.is_err() {
            failed = middle;
        } else {
            done = middle;
        }
    }
    let (answer, _, record) = stuck(done - 1);
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((
            crate::record::WaitSite::RegistrationFinalI2c,
            crate::record::Transaction::AnalogBus(
                crate::analog::i2c::analog_i2c::sdm::update_enable::UPDATE_ENABLE.address()
            )
        ))
    );
}
