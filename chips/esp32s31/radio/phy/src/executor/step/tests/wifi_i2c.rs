//! The T3 family on the journal of register accesses, over the analog
//! master's model: its two field writes against the vendor's, written out
//! as HAL operations on a second journal, the band's commit, and the
//! record of a write that ran out.

use oer_chips_esp32s31_hal::{
    peripherals::analog_bus::{self, model::bus_view, routed_field},
    radio::{
        domain::PhyHardware,
        phy::{
            devices::{
                AnalogAsWritten, AnalogMaster, HostScript, PbusScript, PhyDevices, WifiBaseband,
            },
            registers::{
                analog_master,
                journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
            },
        },
    },
};
use oer_tools_test_journal::{AsWritten, JournalLog, compare_runs_by};

use super::*;
use crate::{
    analog::i2c::analog_i2c,
    journal_runs::{Mark, Marking, poll},
    record::{PhyRecord, Transaction, WaitSite},
    state::{PhyConfig, PhyState},
    tracking::{
        i2c::PhyWifiI2cTrackingBand as Band,
        parameters::{
            PhyParamTrackingCompletion, PhyParamTrackingPolicy, PhyParamTrackingTransition,
            PhyParamTrackingWifiI2cTransition,
        },
    },
};

fn state(temperature: i16) -> PhyState {
    let mut state = PhyState::new(PhyConfig::production());
    state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
        temperature,
        sensor_index: 3,
        next_dac: 4,
        found_dac: 4,
    });
    state
}

fn child(state: &mut PhyState) -> PhyParamTrackingWifiI2cTransition<'_> {
    let mut policy = PhyParamTrackingPolicy::for_registered_state(state);
    policy.rfpll_cap_tracking_enabled = false;
    let mut parent = PhyParamTrackingTransition::new(policy);
    parent
        .advance(PhyParamTrackingCompletion::EnteredCritical)
        .expect("enter the tracking owner");
    parent.begin_wifi_i2c_tracking(state).expect("T3 selected")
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

/// `body` over the chip's blocks on `log`, its settles and waits marked.
fn marked(
    log: &mut JournalLog<Devices, Mark>,
    body: impl FnOnce(&Marking<'_, Devices>, &mut PhyHardware<'_, JournalPlacement<'_, Devices, Mark>>),
) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Marking::new(log);
    with_hardware(log, memories, |hardware| body(&counter, hardware))
        .expect("each memory holds its block's window");
}

/// The family's run over hosts idle as `idle` says: its result, and its
/// journal with the models after it.
fn run(
    state: &mut PhyState,
    idle: HostIdle,
) -> (
    Result<PhyParamTrackingCompletion, Failure>,
    JournalLog<Devices>,
) {
    let mut log = JournalLog::new(devices(idle));
    let memories = RadioMemories::new(&mut log, 0);
    let counter = log.time();
    let result = with_hardware(&log, memories, |hardware| {
        super::super::wifi_i2c::run_param_wifi_i2c(counter, child(state), hardware)
    })
    .expect("each memory holds its block's window");
    (result, log)
}

#[test]
fn each_changed_band_writes_its_two_fields_as_the_vendor_does() {
    // SOURCE: `phy_tx_i2c_track`: from the nominal band, the cold band
    // (below -19) writes 10 then 15, the elevated (55 to 94) 8 then 15,
    // the hot (above 94) 6 then 15, each one field write of the bus.
    use analog_i2c::txrf::{
        wifi_tx_temperature_tracking_0::WIFI_TX_TEMPERATURE_TRACKING_0 as FIRST,
        wifi_tx_temperature_tracking_1::WIFI_TX_TEMPERATURE_TRACKING_1 as SECOND,
    };
    for (temperature, first) in [(-30, 10), (70, 8), (100, 6)] {
        // Each run on a journal of its own, compared by the bus's view.
        assert_eq!(
            compare_runs_by(
                || devices(HostIdle::AtFirstRead),
                bus_view,
                |log| {
                    marked(log, |counter, hardware| {
                        let mut state = state(temperature);
                        let result = super::super::wifi_i2c::run_param_wifi_i2c(
                            counter,
                            child(&mut state),
                            hardware,
                        );
                        assert!(result.is_ok());
                    })
                },
                |log| {
                    marked(log, |counter, hardware| {
                        for (label, field, value) in [
                            ("phy_wifi_i2c: the first field", FIRST, first),
                            ("phy_wifi_i2c: the second field", SECOND, 15),
                        ] {
                            counter.label(label);
                            analog_bus::write_field(
                                analog_master(hardware),
                                routed_field(field)
                                    .expect("a host serves TXRF")
                                    .place(value)
                                    .expect("the value fits its field"),
                                poll(counter, 20),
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
fn a_changed_band_writes_both_fields_then_commits_it() {
    let mut state = state(100);
    let (result, log) = run(&mut state, HostIdle::AtFirstRead);
    assert_eq!(
        result,
        Ok(PhyParamTrackingCompletion::WifiI2cTracked { band_changed: true })
    );
    // Two field writes, each a read command and a write command.
    let analog = &log.answers().analog;
    assert_eq!(analog.commands(), 4);
    assert_eq!(analog.busy_at_last_read(), Some(false));
    assert_eq!(
        state.wifi_i2c_tracking_parameters().previous_band,
        Band::Hot
    );
    assert_eq!(*state.record(), PhyRecord::Clean);
}

#[test]
fn an_unchanged_band_finishes_without_hardware() {
    let mut state = state(25);
    let (result, log) = run(&mut state, HostIdle::AtFirstRead);
    assert_eq!(
        result,
        Ok(PhyParamTrackingCompletion::WifiI2cTracked {
            band_changed: false
        })
    );
    assert_eq!(log.accesses().len(), 0);
}

#[test]
fn a_write_that_runs_out_leaves_the_band_and_is_recorded() {
    let mut state = state(100);
    let (result, log) = run(&mut state, HostIdle::Never);
    assert_eq!(result, Err(Failure::TimedOut));
    // The host never idle at the start: no command was published.
    assert_eq!(log.answers().analog.commands(), 0);
    assert_eq!(
        state.wifi_i2c_tracking_parameters().previous_band,
        Band::Nominal
    );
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
