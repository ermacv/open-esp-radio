//! `phy_bb_init`'s Wi-Fi branch as one program: the calibration clock, the
//! baseband in its calibration mode and inside it the forced digital gain,
//! the TX chain, TX CFR, the Bluetooth step and PBUS memory under the gain,
//! then the receive chain, the AGC's enable and the channel, then the idle
//! mode, the I2C TX rate and the TX power tracking.
//!
//! Two scopes hold the baseband's levels, each taken down once on every
//! way out ([`crate::scope::within_waiting`]): the calibration mode (its
//! take-down the idle mode) and the forced digital gain inside it (its
//! take-down the gain's disable). The success trace is the vendor's, write
//! for write: the gain's scope ends after PBUS memory, the calibration
//! mode's after the channel. The AGC is a state inside the calibration
//! mode, not a level: the RX table's init and the step before the channel
//! enable it, the channel disables and enables it, the RF's close
//! disables it.
//!
//! DEPARTURE (same state, failure paths only; the owner's word of
//! 2026-12-07, tasks/622): after any failure the vendor's
//! `phy_bb_init` writes the gain's disable, the idle mode and the AGC's
//! enable (`FailureDisableForcedDigitalGain`, `FailureSetIdle`,
//! `FailureEnableAgc`, in that order). Ours takes down the scopes still
//! open, in the reverse of their set-up: the gain's disable while its
//! scope is open (not again once it ended), then the idle mode; no AGC
//! enable. The end state is the same one step later: a failed
//! registration drops the PHY's core, whose destructor
//! (`target_port/owner.rs`, `take_down_hardware`) runs every edge of the
//! RF's close, the AGC's disable among them (the last of
//! `PHY_RF_CLOSE_OPERATIONS`), then switches the PHY's own fields off; the
//! vendor's AGC enable would be undone by it. No stand run shows this
//! order: a calibration's fault cannot be made on the stand. The host's
//! tests on the device models hold it (`journal_tests::baseband`).

use core::convert::Infallible;

use oer_chips_esp32s31_hal::{
    system::owner::PhyInitializationAccess,
    types::{BasebandMode, PhyForcedDigitalGain, PhyTxPowerTracking},
};

use super::{PhyTargetObserver, PhyTargetPortError, RF_OPERATION_LIMIT, TargetCompleter, Timer};
use crate::{
    calibration::baseband::{
        PhyBbInitFailure as Failure, PhyBbTemperaturePass, PhyTxCfrAction, PhyTxCfrMmioBinding,
        PhyTxCfrTransition, REGISTER_INIT, RX_TABLE_INIT,
    },
    calibration::bluetooth::{
        PhyBluetoothTxGainInitExternalBinding, PhyBluetoothTxGainInitLocalStep,
    },
    channel::{
        PhyChipChannelAction, PhyChipChannelExternalBinding, PhyChipChannelRequest,
        PhyChipChannelTransition,
    },
    executor::wait::PhyShortDelay,
    record::WaitSite,
    scope::{Level, within_waiting},
    state::PhyState,
};

/// What ends the program before its end: the radio's failure, its site in
/// the record, or the port's.
pub(super) enum Stop {
    Failure(Failure),
    Port(PhyTargetPortError),
}

impl From<Infallible> for Stop {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

/// The baseband in its calibration mode: set up by the calibration mode,
/// taken down by the idle mode.
struct CalibrationMode<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for CalibrationMode<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Calibration,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Idle,
        );
        None
    }
}

/// The forced digital gain: enabled at its set-up, disabled at its
/// take-down, both at the vendor's -120.
struct ForcedGain<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for ForcedGain<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Enabled,
            -120,
            -120,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Disabled,
            -120,
            -120,
        );
        None
    }
}

/// The program, whole, over `state`'s places; the channel the registration
/// tunes to is `channel_or_frequency`. The radio's failure is the inner
/// answer, with its site in the record; the port's the outer.
pub(super) async fn baseband<D, T, P, R, O>(
    completer: &TargetCompleter<'_, D, T>,
    platform: &mut P,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    channel_or_frequency: u16,
) -> Result<Result<(), Failure>, PhyTargetPortError>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess + crate::executor::step::Registers,
    O: PhyTargetObserver,
{
    registers.enable_phy_calibration_clock();
    let calibrated = within_waiting(
        CalibrationMode {
            registers: &mut *registers,
        },
        async |mode: &mut CalibrationMode<'_, R>| {
            within_waiting(
                ForcedGain {
                    registers: &mut *mode.registers,
                },
                async |gain: &mut ForcedGain<'_, R>| {
                    transmit(completer, gain.registers, state).await
                },
            )
            .await?;
            receive(completer, mode.registers, observer, state)?;
            // REDUNDANT: the AGC's second enable (`phy_bb_init`'s, after the RX
            // table's init enabled it): its first write clears the disable bit
            // (`AGC_ANTENNA_CONTROL` bit 29), which is clear already: no disabler
            // runs between the two enables (`cargo blobray callers` over the
            // pinned ROM and libphy: `phy_xpd_rf`, `phy_xpd_rf_new`,
            // `phy_chip_set_chan`, `phy_chip_set_chan_offset`; tasks/622, "The
            // second AGC enable, checked"). Not known: whether its forced-gain
            // pulse (`AGC_SHARED_CONTROL` set, then cleared) is needed after the
            // RX gain, the register init and the AGC's updates rewrote the AGC's
            // registers; only the stand can show it, so the enable stays whole.
            crate::hardware::enable_phy_agc(mode.registers);
            channel(
                completer,
                platform,
                mode.registers,
                observer,
                state,
                channel_or_frequency,
            )
            .await
        },
    )
    .await;
    match calibrated {
        Ok(()) => {}
        Err(Stop::Failure(failure)) => return Ok(Err(failure)),
        Err(Stop::Port(error)) => return Err(error),
    }
    oer_chips_esp32s31_hal::radio::phy::baseband::configure_i2c_tx_rate(registers);
    oer_chips_esp32s31_hal::radio::phy::baseband::configure_tx_power_tracking(
        registers,
        PhyTxPowerTracking::Enabled,
    );
    Ok(Ok(()))
}

/// Under the forced gain: the TX chain, TX CFR, the Bluetooth step and PBUS
/// memory.
pub(super) async fn transmit<D, T, R>(
    completer: &TargetCompleter<'_, D, T>,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess + crate::executor::step::Registers,
{
    let (results, record) = state.tx_results_and_record();
    let done =
        match super::calibration::tx_chain::<D, _>(completer.timer, registers, results, record) {
            Ok(Ok(done)) => done,
            Ok(Err(failure)) => return Err(Stop::Failure(failure)),
            Err(error) => return Err(Stop::Port(error)),
        };
    state.apply_tx_chain_temperature();
    tx_cfr(registers)?;
    // REDUNDANT: the Bluetooth TX gain step at a Wi-Fi registration: a
    // whole procedure (frequency, capacitance, TX DC, TX power, TX DC
    // through the power detector, the gain image) whose results nothing
    // reads after it. The vendor runs it in the PHY's common calibration,
    // whichever radio enabled the PHY (SOURCE:
    // HW_S31_BLUETOOTH_GAIN_STEP_20261129). Not known: whether Wi-Fi needs
    // what it leaves (the gain memory it publishes, the analog and PBUS
    // state it ends in), so it stays.
    bluetooth(completer, registers, state, done).await?;
    crate::analog::pbus::memory::pbus_memory(registers);
    Ok(())
}

/// The Bluetooth step, whole, after the TX chain whose proof it takes.
async fn bluetooth<D, T, R>(
    completer: &TargetCompleter<'_, D, T>,
    registers: &mut R,
    state: &mut PhyState,
    done: crate::tx::chain::TxChainDone,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess + crate::executor::step::Registers,
{
    let mut transition = state.bluetooth_tx_gain_init_transition(
        // Nested in the registration's force-TX/RX pair.
        crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST.nested(),
        done,
    );
    for _ in 0..RF_OPERATION_LIMIT {
        match transition
            .step_local()
            .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?
        {
            PhyBluetoothTxGainInitLocalStep::StateAdvanced => {}
            PhyBluetoothTxGainInitLocalStep::External(action) => {
                let binding = PhyBluetoothTxGainInitExternalBinding::lower(action)
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
                let completion = completer
                    .complete_bluetooth_tx_gain(binding, registers, state.record_mut())
                    .await
                    .map_err(Stop::Port)?;
                transition
                    .advance_external(completion)
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
            }
            // The Bluetooth step's results are its own: nothing reads them
            // after it.
            PhyBluetoothTxGainInitLocalStep::Complete(_) => return Ok(()),
            PhyBluetoothTxGainInitLocalStep::Failed(failure) => {
                return Err(Stop::Failure(Failure::BluetoothTxGain(failure)));
            }
        }
    }
    Err(Stop::Port(PhyTargetPortError::RfOperationLimit))
}

/// TX CFR's table, whole: its start index read, then its entries.
fn tx_cfr<R: PhyInitializationAccess>(registers: &mut R) -> Result<(), Stop> {
    let mut transition = PhyTxCfrTransition::new();
    for _ in 0..RF_OPERATION_LIMIT {
        match transition.action() {
            PhyTxCfrAction::Complete(_) => return Ok(()),
            action => {
                let binding = PhyTxCfrMmioBinding::new(action)
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
                transition
                    .advance(binding.execute_target(registers))
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
            }
        }
    }
    Err(Stop::Port(PhyTargetPortError::RfOperationLimit))
}

/// After the forced gain, in the calibration mode: the second temperature,
/// RX IQ, the RX table, the saturation check around RX gain, the register
/// init and the AGC's updates.
pub(super) fn receive<D, T, R, O>(
    completer: &TargetCompleter<'_, D, T>,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess + crate::executor::step::Registers,
    O: PhyTargetObserver,
{
    let temperature = crate::analog::temperature::temperature(
        completer.timer,
        registers,
        state.record_mut(),
        WaitSite::BasebandTemperatureSecond,
    )
    .map_err(|fault| {
        Stop::Failure(Failure::Temperature {
            pass: PhyBbTemperaturePass::Second,
            fault,
        })
    })?;
    state.apply_temperature_outcome(temperature);
    let parameters = state.rx_iq_parameters();
    let coefficient = crate::rx::iq::rx_iq_init::<D, _, _>(
        completer.timer,
        registers,
        &parameters,
        state.record_mut(),
    )
    .map_err(|fault| Stop::Failure(Failure::RxIq(fault)))?;
    state.apply_rx_iq_outcome(coefficient);
    crate::hardware::configure_phy_rx_table(registers, RX_TABLE_INIT);
    oer_chips_esp32s31_hal::radio::phy::agc::enable_rf_rx_saturation(registers);
    let saturation = crate::rx::saturation::rx_saturation::<D, _>(
        completer.timer,
        registers,
        state.record_mut(),
        WaitSite::RxSaturation,
    )
    .map_err(|fault| Stop::Failure(Failure::RxSaturation(fault)))?;
    state.apply_rx_saturation(saturation);
    let parameters = state.rx_gain_init_parameters();
    let (tables, record) = state.rx_gain_tables_and_record();
    #[cfg(not(feature = "radio-health"))]
    let _ = &observer;
    crate::rx::gain::rx_gain::<D, _, _, _>(
        completer.timer,
        registers,
        parameters,
        tables,
        record,
        #[cfg(not(feature = "radio-health"))]
        |_, _| {},
        #[cfg(feature = "radio-health")]
        |operation, event| observer.tracking_operation(operation, event),
    )
    .map_err(|fault| Stop::Failure(Failure::RxGain(fault)))?;
    state.commit_rx_gain_tables();
    oer_chips_esp32s31_hal::radio::phy::agc::disable_rf_rx_saturation(registers);
    // REDUNDANT: `phy_reg_init` again: the RX table's init ran it already
    // (`hardware::configure_phy_rx_table`), with the same constants but its
    // two indices (0x4f/0x4f there, the generated tables' 71/75 here), and
    // its other writes take no input (`hardware::configure_phy_registers`).
    // Not known: whether the first run's other writes are needed by the
    // saturation check and the RX gain between the two, so both stay.
    crate::hardware::configure_phy_registers(registers, REGISTER_INIT);
    // REDUNDANT: the AGC's register update again: the RX table's init ran
    // it already (`hardware::configure_phy_rx_table`), and it takes no
    // input (`agc::update_baseband_registers`). Not known: whether the
    // steps between (saturation check, RX gain) need the first one, so
    // both stay.
    crate::hardware::configure_phy_bb_agc_register_update(registers);
    oer_chips_esp32s31_hal::radio::phy::agc::update_post_initialization(registers);
    Ok(())
}

/// The channel, whole, inside the registration's force-TX/RX pair; its
/// outcome is the state's.
pub(super) async fn channel<D, T, P, R, O>(
    completer: &TargetCompleter<'_, D, T>,
    platform: &mut P,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    channel_or_frequency: u16,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess + crate::executor::step::Registers,
    O: PhyTargetObserver,
{
    let mut transition = PhyChipChannelTransition::at_depth(
        PhyChipChannelRequest {
            channel_or_frequency,
            cbw: 0,
            parameters: state.channel_parameters(),
        },
        crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST.nested(),
    );
    for _ in 0..RF_OPERATION_LIMIT {
        match transition.action() {
            PhyChipChannelAction::Complete(outcome) => {
                state.apply_channel_outcome(outcome);
                return Ok(());
            }
            PhyChipChannelAction::Failed(failure) => {
                return Err(Stop::Failure(Failure::Channel(failure)));
            }
            action => {
                let binding = PhyChipChannelExternalBinding::lower(action)
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
                let completion = completer
                    .complete_channel(binding, platform, registers, observer, state.record_mut())
                    .await
                    .map_err(Stop::Port)?;
                transition
                    .advance(completion)
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
            }
        }
    }
    Err(Stop::Port(PhyTargetPortError::RfOperationLimit))
}
