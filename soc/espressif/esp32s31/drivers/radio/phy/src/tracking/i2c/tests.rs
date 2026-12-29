use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{AsWritten, JournalLog, compare_runs_by};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use super::*;
use crate::tracking::Temperature;
use crate::{
    analog::i2c::analog_i2c,
    fault::PhyFault,
    journal_runs::{RunCounter, poll},
    record::{PhyRecord, Transaction, WaitSite},
    state::{PhyConfig, PhyState},
};

#[test]
fn temperature_partition_matches_all_reviewed_boundaries() {
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(Temperature::from_celsius(-20)),
        PhyWifiI2cTrackingBand::Cold
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(Temperature::from_celsius(-19)),
        PhyWifiI2cTrackingBand::Nominal
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(Temperature::from_celsius(54)),
        PhyWifiI2cTrackingBand::Nominal
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(Temperature::from_celsius(55)),
        PhyWifiI2cTrackingBand::Elevated
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(Temperature::from_celsius(94)),
        PhyWifiI2cTrackingBand::Elevated
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(Temperature::from_celsius(95)),
        PhyWifiI2cTrackingBand::Hot
    );
}

// The procedure on the journal of register accesses, over the analog
// master's model: its two field writes against the vendor's, written out
// as HAL operations on a second journal, the band written in the state,
// and the record of a write that ran out.

fn state(temperature: i16) -> PhyState {
    let mut state = PhyState::new(PhyConfig::production());
    measured(&mut state, temperature);
    state
}

/// The state behind a pass at `before`, whose band it has, now at `temperature`.
fn moved(before: i16, temperature: i16) -> PhyState {
    let mut state = state(before);
    assert!(run(&mut state, HostIdle::AtFirstRead).0.is_ok());
    measured(&mut state, temperature);
    state
}

fn measured(state: &mut PhyState, temperature: i16) {
    state.apply_temperature_outcome(crate::PhyTemperatureOutcome {
        temperature: Temperature::from_celsius(temperature),
        sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
        next_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
    });
}

type Devices = PhyDevices<AsWritten, AnalogAsWritten>;

/// The models: the hosts idle as `idle` says, every register read as
/// written, 0xa5 before.
fn devices(idle: HostIdle) -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(HostScript::Idle(idle), AnalogAsWritten::new(0xa5)),
        AsWritten,
    )
}

/// `body` over the chip's blocks on `log`, on the run's counter.
fn journalled(
    log: &mut JournalLog<Devices>,
    body: impl FnOnce(
        &RunCounter<'_, Devices>,
        &mut SensedHardware<
            '_,
            JournalPlacement<'_, Devices, oer_portable_machine_model::Unmarked>,
            oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
        >,
    ),
) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = RunCounter::new(log);
    with_sensed_hardware(log, memories, |hardware| body(&counter, hardware))
        .expect("each memory holds its block's window");
}

/// The family's run over hosts idle as `idle` says: its result, and its
/// journal with the models after it.
fn run(
    state: &mut PhyState,
    idle: HostIdle,
) -> (
    Result<crate::tracking::parameters::Updated, PhyFault>,
    JournalLog<Devices>,
) {
    let mut log = JournalLog::new(devices(idle));
    let memories = RadioMemories::new(&mut log, 0);
    let counter = &log;
    let result = with_sensed_hardware(&log, memories, |hardware| track(counter, hardware, state))
        .expect("each memory holds its block's window");
    (result, log)
}

#[test]
fn each_changed_band_writes_its_two_fields_as_the_vendor_does() {
    // SOURCE: `phy_tx_i2c_track`: from the nominal band, the cold band
    // (below -19) writes 10 then 15, the elevated (55 to 94) 8 then 15,
    // the hot (above 94) 6 then 15, and back from the elevated the nominal
    // 10 then 13, each one field write of the bus.
    use analog_i2c::txrf::{
        wifi_tx_temperature_tracking_0::WIFI_TX_TEMPERATURE_TRACKING_0 as FIRST,
        wifi_tx_temperature_tracking_1::WIFI_TX_TEMPERATURE_TRACKING_1 as SECOND,
    };
    for (before, temperature, first, second) in [
        (20, -30, 10, 15),
        (20, 70, 8, 15),
        (20, 100, 6, 15),
        (70, 20, 10, 13),
    ] {
        // Each run on a journal of its own, compared by the bus's view.
        assert_eq!(
            compare_runs_by(
                || devices(HostIdle::AtFirstRead),
                bus_view,
                |log| {
                    journalled(log, |counter, hardware| {
                        let mut state = moved(before, temperature);
                        assert_eq!(
                            track(counter, hardware, &mut state),
                            Ok(crate::tracking::parameters::Updated::Updated)
                        );
                    })
                },
                |log| {
                    journalled(log, |counter, hardware| {
                        for (label, field, value) in [
                            ("phy_wifi_i2c: the first field", FIRST, first),
                            ("phy_wifi_i2c: the second field", SECOND, second),
                        ] {
                            counter.label(label);
                            analog_bus::write_field(
                                analog_master(hardware),
                                routed_field(field)
                                    .expect("a host serves TXRF")
                                    .place(value)
                                    .expect("the value fits its field"),
                                poll(counter, Duration::from_micros(20)),
                            )
                            .expect("the host idles");
                        }
                    })
                },
            ),
            None,
            "{temperature}"
        );
    }
}

#[test]
fn a_changed_band_writes_both_fields_then_the_band() {
    let mut state = state(100);
    let (result, log) = run(&mut state, HostIdle::AtFirstRead);
    assert_eq!(result, Ok(crate::tracking::parameters::Updated::Updated));
    // Two field writes, each a read command and a write command.
    let analog = &log.answers().analog;
    assert_eq!(analog.commands(), 4);
    assert_eq!(analog.busy_at_last_read(), Some(false));
    assert_eq!(state.wifi_i2c_band(), PhyWifiI2cTrackingBand::Hot);
    assert_eq!(*state.record(), PhyRecord::CLEAN);
}

#[test]
fn an_unchanged_band_finishes_without_hardware() {
    let mut state = state(25);
    let (result, log) = run(&mut state, HostIdle::AtFirstRead);
    assert_eq!(result, Ok(crate::tracking::parameters::Updated::Unchanged));
    assert_eq!(log.accesses().len(), 0);
}

#[test]
fn a_write_that_runs_out_leaves_the_band_and_is_recorded() {
    let mut state = state(100);
    let (result, log) = run(&mut state, HostIdle::Never);
    assert_eq!(result, Err(PhyFault));
    // The host never idle: the field write's read published its command at
    // once (as the ROM's read leaf) and ran out waiting for its completion;
    // no write was published.
    assert_eq!(log.answers().analog.commands(), 1);
    assert_eq!(state.wifi_i2c_band(), PhyWifiI2cTrackingBand::Nominal);
    let first = analog_i2c::txrf::wifi_tx_temperature_tracking_0::WIFI_TX_TEMPERATURE_TRACKING_0;
    assert_eq!(
        state
            .record()
            .last()
            .map(|last| (last.site, last.transaction)),
        Some((
            WaitSite::TrackingField,
            Transaction::AnalogBus(first.address())
        ))
    );
}
