//! The T3 family on the journal of register accesses: its two field writes,
//! whole, the band's commit, and the record of a write that ran out.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    HostAnswers, HostEnd, HostIdle, RadioMemories, with_hardware,
};
use oer_portable_mmio::journal::JournalLog;
use oer_portable_time_virtual::VirtualCounter;

use super::*;
use crate::{
    analog::i2c::{Address, analog_i2c},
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

/// The family's run over hosts idle as `idle` says, every read answered
/// 0xa5: its result, where it left the hosts, and its accesses' count.
fn run(
    state: &mut PhyState,
    idle: HostIdle,
) -> (Result<PhyParamTrackingCompletion, Failure>, HostEnd, usize) {
    let mut log = JournalLog::new(HostAnswers::new(idle, |_: Address| Some(0xa5)));
    let memories = RadioMemories::new(&mut log, 0);
    let counter = VirtualCounter::new(0, 1);
    let result = with_hardware(&log, memories, |hardware| {
        super::super::wifi_i2c::run_param_wifi_i2c(&counter, child(state), hardware)
    })
    .expect("each memory holds its block's window");
    let accesses = log.accesses();
    (result, HostEnd::of(&accesses), accesses.len())
}

#[test]
fn a_changed_band_writes_both_fields_then_commits_it() {
    let mut state = state(100);
    let (result, end, _) = run(&mut state, HostIdle::AtFirstRead);
    assert_eq!(
        result,
        Ok(PhyParamTrackingCompletion::WifiI2cTracked { band_changed: true })
    );
    // Two field writes, each a read command and a write command.
    assert_eq!(
        end,
        HostEnd {
            commands: 4,
            busy_at_last_read: Some(false)
        }
    );
    assert_eq!(
        state.wifi_i2c_tracking_parameters().previous_band,
        Band::Hot
    );
    assert_eq!(*state.record(), PhyRecord::Clean);
}

#[test]
fn an_unchanged_band_finishes_without_hardware() {
    let mut state = state(25);
    let (result, _, accesses) = run(&mut state, HostIdle::AtFirstRead);
    assert_eq!(
        result,
        Ok(PhyParamTrackingCompletion::WifiI2cTracked {
            band_changed: false
        })
    );
    assert_eq!(accesses, 0);
}

#[test]
fn a_write_that_runs_out_leaves_the_band_and_is_recorded() {
    let mut state = state(100);
    let (result, end, _) = run(&mut state, HostIdle::Never);
    assert_eq!(result, Err(Failure::TimedOut));
    // The host never idle at the start: no command was published.
    assert_eq!(end.commands, 0);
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
