//! The registration with one of its devices stopped at each of its commands in turn: every exit
//! by a fault of every procedure it joins, each with its levels taken down. The module's name keeps
//! it out of the first stage of a run of mutants, which runs a crate's tests for each.

use std::vec::Vec;

use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::{
    Measurement, TxDcMeasurement, TxDcScript,
};
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::{
    FrequencyReadiness, FrequencySynthesizer,
};
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::{
    Estimator, EstimatorScript, Readiness,
};
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::{Pbus, PbusScript};
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::{Conversion, Sar, SarScript};

use super::Devices;
use super::registration::{ESTIMATOR, SAR, TX_DC, models, models_of, registered_accesses};
use crate::fault::PhyFault;
use crate::record::{Cause, WaitSite as Site};

/// The registration over what `devices` makes for each command, from the first to the one past the
/// last, with which it ends done: the waits that ran out, in the order of the commands, a site that
/// follows itself once. Each run that is stopped ends with its fault, and its levels are down
/// (`registered_accesses`). The runs are shared among threads: each has a journal of its own.
fn sites(devices: impl Fn(usize) -> Devices + Sync) -> Vec<(Site, Cause)> {
    const THREADS: usize = 4;
    const MOST: usize = 4_000;
    let run = |command: usize| {
        let (answer, _, record) = registered_accesses(devices(command));
        match answer {
            Ok(()) => None,
            Err(PhyFault) => Some(record.last_cause().expect("the record keeps where")),
        }
    };
    let mut ran: Vec<Vec<(Site, Cause)>> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|first| {
                scope.spawn(move || {
                    (first..MOST)
                        .step_by(THREADS)
                        .map_while(run)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("the thread ends"))
            .collect()
    });
    let commands: usize = ran.iter().map(Vec::len).sum();
    assert!(commands < MOST, "the registration ends within its commands");
    for of_thread in &mut ran {
        of_thread.reverse();
    }
    let mut sites: Vec<_> = (0..commands)
        .map(|command| {
            ran[command % THREADS]
                .pop()
                .expect("every command before the last ran")
        })
        .collect();
    sites.dedup();
    sites
}

/// `sites`, each with the one cause of the device that stopped.
fn at(cause: Cause, sites: &[Site]) -> Vec<(Site, Cause)> {
    sites.iter().map(|site| (*site, cause)).collect()
}

#[test]
fn every_command_of_the_analog_bus_ends_it_at_its_site() {
    assert_eq!(
        sites(|command| models_of(HostScript::StuckFrom(command))),
        at(
            Cause::AnalogBus,
            &[
                Site::ColdI2cConfiguration,
                Site::ColdOpenI2c,
                Site::ColdI2cConfiguration,
                Site::ColdRcCalibration,
                Site::ColdI2cConfiguration,
                Site::ColdChargePump,
                Site::ColdI2cConfiguration,
                Site::CrystalDuty,
                Site::CrystalDutyFrequency,
                Site::CrystalDuty,
                Site::CrystalDutyFrequency,
                Site::CrystalDuty,
                Site::ChannelFrequencyInit,
                Site::TxCapField,
                Site::BasebandTemperatureFirst,
                Site::TxPowerField,
                Site::BasebandDcode,
                Site::TxIqField,
                Site::TxIqTemperature,
                Site::TxIqField,
                Site::BluetoothTxCapField,
                Site::BluetoothTxPowerControl,
                Site::BasebandTemperatureSecond,
                Site::RxIqInit,
                Site::RxIqLoopback,
                Site::RxGainField,
                Site::ChannelTemperature,
                Site::ChannelTxCap,
                Site::RegistrationTemperature,
                Site::RegistrationFinalI2c
            ]
        )
    );
}

#[test]
fn every_force_test_ends_it_at_its_site() {
    assert_eq!(
        sites(|command| {
            let mut devices = models(HostIdle::AtFirstRead);
            devices.fe.pbus = Pbus::new(PbusScript::StuckFrom(command));
            devices
        }),
        at(
            Cause::Pbus,
            &[
                Site::ColdPbusClear,
                Site::CrystalDuty,
                Site::TxDcOffset,
                Site::TxPowerDetector,
                Site::TxCapEnvironment,
                Site::TxPowerEnvironment,
                Site::TxDcPowerDetector,
                Site::TxIqEnvironment,
                Site::BluetoothTxDcOffset,
                Site::BluetoothTxPowerEnvironment,
                Site::BluetoothTxDcPowerDetector,
                Site::RxIqInit,
                Site::RxSaturation,
                Site::RxGain
            ]
        )
    );
}

#[test]
fn every_switch_of_the_frequency_ends_it_at_its_site() {
    assert_eq!(
        sites(|switch| {
            let mut devices = models(HostIdle::AtFirstRead);
            devices.fe.frequency =
                FrequencySynthesizer::with_readiness(0, FrequencyReadiness::StuckFrom(switch));
            devices
        }),
        at(
            Cause::FrequencyReady,
            &[
                Site::TxCapFrequency,
                Site::TxPowerFrequency,
                Site::BasebandDcode,
                Site::TxIqInitFrequency,
                Site::BluetoothTxGainFrequency,
                Site::BluetoothTxPowerFrequency,
                Site::RxIqInitFrequency,
                Site::RxGainFrequency,
                Site::ChannelFrequency
            ]
        )
    );
}

fn number(of: usize) -> u32 {
    u32::try_from(of).expect("a run's measurements")
}

#[test]
fn every_conversion_of_the_power_detector_ends_it_at_its_site() {
    assert_eq!(
        sites(|conversion| {
            let mut devices = models(HostIdle::AtFirstRead);
            devices.fe.sar = Sar::new(SarScript {
                ready: Conversion::StuckFrom(number(conversion)),
                ..SAR
            });
            devices
        }),
        at(
            Cause::SarReady,
            &[
                Site::TxPowerDetector,
                Site::TxCap,
                Site::TxPower,
                Site::TxDcPowerDetectorSearch,
                Site::TxIq,
                Site::BluetoothTxPowerConversion,
                Site::BluetoothTxDcPowerDetectorSearch
            ]
        )
    );
}

#[test]
fn every_measurement_of_the_tx_dc_ends_it_at_its_site() {
    assert_eq!(
        sites(|measurement| {
            let mut devices = models(HostIdle::AtFirstRead);
            devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
                ready: Measurement::StuckFrom(number(measurement)),
                ..TX_DC
            });
            devices
        }),
        at(
            Cause::TxDcReady,
            &[Site::TxDcOffset, Site::BluetoothTxDcOffset]
        )
    );
}

#[test]
fn every_estimate_ends_it_at_its_site() {
    assert_eq!(
        sites(|estimate| {
            let mut devices = models(HostIdle::AtFirstRead);
            devices.fe.estimator = Estimator::new(EstimatorScript {
                ready: Readiness::For(number(estimate)),
                ..ESTIMATOR
            });
            devices
        }),
        at(
            Cause::EstimatorReady,
            &[
                Site::CrystalDuty,
                Site::RxDcOffset,
                Site::RxIqGain,
                Site::RxGain
            ]
        )
    );
}
