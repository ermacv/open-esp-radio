//! Complete ESP32-S31 target port for the recovered PHY transitions.
//!
//! This module owns the target-side composition of the individual PHY state
//! machines. Runtime RX/TX calibration executes synchronously after physical
//! admission; asynchronous time remains available to longer registration,
//! tracking and lifecycle edges. Applications inject timing capabilities and
//! an optional observer; they must not reconstruct the recovered hardware
//! contract.

use crate::executor::wait::{Kind, PhyShortDelay, delay};
use oer_portable_cooperate::CooperativeTimer as Timer;

use core::marker::PhantomData;

mod baseband;
pub mod calibration;
pub(crate) mod channel;
pub(crate) mod pass;
pub(crate) mod tracking;

use crate::{
    PhyRegisterRunError,
    analog::i2c::PhyRfInitPrefixCompletion,
    calibration::{
        bluetooth::{
            PhyBluetoothTxGainInitCompletion, PhyBluetoothTxGainInitExternalBinding,
            PhyBluetoothTxPowerCompletion, PhyBluetoothTxPowerExternalBinding,
        },
        cold::PhyColdExternalBinding,
        registration::{
            PhyRegisterCompletion, PhyRegisterExternalBinding, PhyRegisterOutcome,
            PhyRegisterTransition,
        },
    },
    channel::ChannelRequest,
    executor::{PhyRegisterPort, run_phy_register},
    record::{PhyRecord, WaitSite},
    state::PhyState,
    target_executor::{PhyTargetPortError, read_i2c_direct, write_i2c_direct},
    tracking::parameters::PhyParamTrackingOutcome,
};

mod owner;
pub use owner::{
    ChannelFailure, CloseFailure, PhyParts, Registered, RegistrationFailure, RfClosed, RfOpen,
    TrackingFailure, WakeFailure, close, disable_wifi_rx, enable_wifi_rx, register, select_channel,
    switch_channel, track, trial_force_loop, trial_read_analog, wake,
};
mod domain;
pub use domain::{PhyRegisterFailed, Registration, register_state};

mod radio_lifecycle;
pub use radio_lifecycle::{
    PhyRfCloseTemperatureFailure, execute_rf_close_with_hal, observe_temperature_with_hal,
};
#[cfg(test)]
mod journal_tests;

use oer_chips_esp32s31_hal::system::owner::{
    PhyInitializationAccess, SharedPhyAccess, SharedPhyContext,
};

/// The maintaining owner's PHY grant-protect request.
///
/// Periodic tracking brackets its RFPLL correction and each calibration
/// branch with this request, where the pinned archive calls
/// `phy_acquire_grant_protect` and `phy_release_grant_protect`. The request
/// raises the PHY's coexistence priority; it is never an ownership proof.
pub trait PhyGrantProtectPort {
    /// Program (`true`) or withdraw (`false`) the request.
    ///
    /// # Errors
    ///
    /// The request is not in the opposite state; nothing is written.
    fn set_grant_protect(&mut self, enabled: bool) -> Result<(), PhyTargetPortError>;
}

impl PhyGrantProtectPort for oer_chips_esp32s31_hal::radio::coex::PhyGrantProtect<'_> {
    fn set_grant_protect(&mut self, enabled: bool) -> Result<(), PhyTargetPortError> {
        if enabled {
            self.acquire()
        } else {
            self.release()
        }
        .map_err(|_| PhyTargetPortError::HardwareInvariant)
    }
}

impl<G: PhyGrantProtectPort + ?Sized> PhyGrantProtectPort for &mut G {
    fn set_grant_protect(&mut self, enabled: bool) -> Result<(), PhyTargetPortError> {
        (**self).set_grant_protect(enabled)
    }
}

const RF_OPERATION_LIMIT: u32 = 100_000;
const MAC_CHANNEL_SETTLE_US: u64 = 20;
const MAC_CHANNEL_IDLE_SETTLE_US: u64 = 5;

/// Optional, synchronous target observations which cannot affect PHY state.
///
/// Production integrations normally use [`NoopPhyTargetObserver`]. Diagnostic
/// code can implement this trait to compare a completed Rust result with ROM or to
/// capture diagnostic MMIO without placing either dependency in this crate.
/// The observer, shared by the callbacks of one operation. A callback takes
/// it for its call; an observer method runs no callback, so nothing finds it
/// taken.
pub(crate) struct ObserverSlot<'o, O>(core::cell::Cell<Option<&'o mut O>>);

impl<'o, O> ObserverSlot<'o, O> {
    fn new(observer: &'o mut O) -> Self {
        Self(core::cell::Cell::new(Some(observer)))
    }

    fn with(&self, observe: impl FnOnce(&mut O)) {
        if let Some(observer) = self.0.take() {
            observe(&mut *observer);
            self.0.set(Some(observer));
        }
    }
}

pub trait PhyTargetObserver {
    /// One completed or expired readiness wait, measured after the 2-us settle.
    fn tx_sar_wait(&mut self, _elapsed_micros: u64, _observations: u16, _ready: bool) {}
    /// Emitted only after the sensor child commits its observed temperature.
    fn temperature_completed(
        &mut self,
        _outcome: crate::analog::temperature::PhyTemperatureOutcome,
    ) {
    }
}

/// Observer used by production integrations which need no diagnostic side
/// channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPhyTargetObserver;

impl PhyTargetObserver for NoopPhyTargetObserver {}

/// Operation counts produced by one PHY registration run.
///
/// Each count saturates: a count that reached its type's top stays there.
/// `rf_operations` grows only while below `RF_OPERATION_LIMIT`, so it ends
/// at that limit at most.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PhyTargetPortCounters {
    pub mmio: u16,
    pub delays: u16,
    pub reset_samples: u16,
    pub rf_operations: u32,
    /// Completed baseband port operations; the retained RX program is one child.
    pub baseband_operations: u32,
}

/// Failure from the concrete target registration runner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetPhyRegisterError {
    Run(PhyRegisterRunError<PhyTargetPortError>),
    MissingCompletedModelOwner,
}

/// Private witness a completed registration spends.
///
/// The field is private to this module, so no sibling module can mint it even
/// though the proof constructor can name the type through crate visibility.
pub(crate) struct TargetRegistrationWitness {
    sealed: (),
}

impl TargetRegistrationWitness {
    const fn new() -> Self {
        Self { sealed: () }
    }

    /// Spend the witness on the registered handle it is the proof of.
    pub(crate) const fn spend(self) {
        let Self { sealed: () } = self;
    }
}

/// Complete target-side implementation of the registration graph port.
pub struct TargetPhyRegisterPort<'a, P, R, D, T, O = NoopPhyTargetObserver> {
    platform: &'a mut P,
    registers: &'a mut R,
    observer: O,
    counters: PhyTargetPortCounters,
    timer: &'a T,
    short: PhantomData<D>,
}

/// How a tracking pass failed: its child's error, the record keeping its
/// site.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetPhyParamTrackingError {
    /// A child's hardware step, or the grant's request.
    Step(PhyTargetPortError),
    /// The calibration tracking.
    Calibration(crate::tracking::calibration::PhyCalibrationTrackingFailure),
}

impl From<PhyTargetPortError> for TargetPhyParamTrackingError {
    fn from(error: PhyTargetPortError) -> Self {
        Self::Step(error)
    }
}

impl oer_portable_diagnostics::DiagnosticPath for TargetPhyParamTrackingError {
    fn push_path(&self, path: &mut oer_portable_diagnostics::DiagPath) {
        match self {
            Self::Step(error) => {
                path.name("Step");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
            Self::Calibration(error) => {
                path.name("Calibration");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
        }
    }
}

/// The MAC's side of a channel switch: its stop, its state and its restart.
pub(crate) trait MacChannelSwitch {
    /// Ask the MAC to stop for the switch.
    fn request_mac_stop(&mut self);
    /// The MAC's activity; zero once it is idle.
    fn mac_active_state(&mut self) -> u8;
    /// Restart the MAC after the switch; the MAC's status word.
    fn restart_mac(&mut self) -> u8;
}

impl<P> MacChannelSwitch
    for oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>
{
    fn request_mac_stop(&mut self) {
        Self::request_mac_stop(self);
    }

    fn mac_active_state(&mut self) -> u8 {
        Self::mac_active_state(self)
    }

    fn restart_mac(&mut self) -> u8 {
        Self::restart_mac(self)
    }
}

/// A channel switch with the MAC stopped around it: the stop, the wait for
/// the MAC's idle state, `select` (the channel's writes) and then the MAC's
/// one restart. A failed `select` returns before the restart.
///
/// # Errors
///
/// A wait refused, the MAC not idle within its polls, or `select`'s error.
pub(crate) async fn with_mac_stopped<
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    C: MacChannelSwitch,
>(
    timer: &T,
    channel: &mut C,
    select: impl AsyncFnOnce(&mut C) -> Result<(), PhyTargetPortError>,
) -> Result<(), PhyTargetPortError> {
    channel.request_mac_stop();
    delay::<D, _>(timer, Kind::Settle, MAC_CHANNEL_SETTLE_US).await?;
    for _ in 0..RF_OPERATION_LIMIT {
        if channel.mac_active_state() == 0 {
            delay::<D, _>(timer, Kind::Settle, MAC_CHANNEL_IDLE_SETTLE_US).await?;
            select(channel).await?;
            channel.restart_mac();
            return Ok(());
        }
        delay::<D, _>(timer, Kind::Completion, 1).await?;
    }
    Err(PhyTargetPortError::HardwareEdgeTimedOut)
}

/// The leaf completer of the target ports, waiting on their timer.
struct TargetCompleter<'t, D, T> {
    timer: &'t T,
    short: PhantomData<D>,
}

impl<'t, D, T> TargetCompleter<'t, D, T> {
    const fn new(timer: &'t T) -> Self {
        Self {
            timer,
            short: PhantomData,
        }
    }
}

impl<
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
> TargetCompleter<'_, D, T>
{
    async fn complete_bluetooth_tx_power(
        &self,
        binding: PhyBluetoothTxPowerExternalBinding,
        registers: &mut impl SharedPhyContext,
        record: &mut PhyRecord,
    ) -> Result<PhyBluetoothTxPowerCompletion, PhyTargetPortError> {
        match binding {
            PhyBluetoothTxPowerExternalBinding::I2c(operation) => {
                use oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlFailure;
                oer_chips_esp32s31_hal::radio::phy::i2c::run_bluetooth_tx_power_control(
                    registers,
                    operation,
                    crate::executor::wait::poll::observed(
                        self.timer,
                        crate::executor::wait::Polled::BusCommand,
                    ),
                )
                .map(PhyBluetoothTxPowerCompletion::I2cControl)
                .map_err(|failure| match failure {
                    // A bus wait that ran out is its edge's timeout, as it
                    // was through the old transaction; no site of the record
                    // names this operation.
                    BluetoothTxPowerControlFailure::Bus(_) => {
                        PhyTargetPortError::HardwareEdgeTimedOut
                    }
                    BluetoothTxPowerControlFailure::TemperatureUnavailable
                    | BluetoothTxPowerControlFailure::RestorePending
                    | BluetoothTxPowerControlFailure::RestoreNotPending => {
                        PhyTargetPortError::HardwareInvariant
                    }
                })
            }
            PhyBluetoothTxPowerExternalBinding::Prepare(parameters) => {
                Ok(PhyBluetoothTxPowerCompletion::Prepare(
                    crate::tx::calibration::enter_tx_calibration(
                        self.timer,
                        registers,
                        parameters,
                        record,
                        WaitSite::TxCalibrationEnvironment,
                    ),
                ))
            }
            PhyBluetoothTxPowerExternalBinding::Cleanup => {
                Ok(PhyBluetoothTxPowerCompletion::Cleanup(
                    crate::tx::calibration::exit_tx_calibration::<D, _>(
                        self.timer,
                        registers,
                        record,
                        WaitSite::TxCalibrationEnvironment,
                    ),
                ))
            }
            PhyBluetoothTxPowerExternalBinding::Pbus(binding) => {
                Ok(crate::analog::pbus::force_for_parent(
                    self.timer,
                    registers,
                    binding,
                    record,
                    WaitSite::BluetoothTxPower,
                ))
            }
            PhyBluetoothTxPowerExternalBinding::ReadPbus(binding) => {
                Ok(binding.execute_target(registers))
            }
            PhyBluetoothTxPowerExternalBinding::Calibration { parameters } => {
                // The Bluetooth step's power place is this frame's; the
                // completion carries the four bytes the step reads of it.
                let mut place = crate::tx::power::PhyTxPowerOutcome::UNMEASURED;
                Ok(PhyBluetoothTxPowerCompletion::Calibration(
                    crate::tx::power::tx_power::<D, _>(
                        self.timer,
                        registers,
                        &parameters,
                        crate::tx::power::PhyTxPowerMode::Bluetooth,
                        &mut place,
                        record,
                        WaitSite::TxPower,
                    )
                    .map(|written| {
                        crate::calibration::bluetooth::PhyBluetoothTxPowerOutcome::of(
                            written.place(),
                        )
                    }),
                ))
            }
        }
    }

    async fn complete_bluetooth_tx_gain(
        &self,
        binding: PhyBluetoothTxGainInitExternalBinding,
        registers: &mut impl SharedPhyContext,
        record: &mut PhyRecord,
    ) -> Result<PhyBluetoothTxGainInitCompletion, PhyTargetPortError> {
        match binding {
            PhyBluetoothTxGainInitExternalBinding::Rfpll(frequency) => {
                Ok(PhyBluetoothTxGainInitCompletion::Rfpll(
                    crate::analog::rfpll::set_table_frequency::<D, _>(
                        self.timer,
                        registers,
                        frequency,
                        record,
                        WaitSite::BluetoothTxGainFrequency,
                    ),
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxCap(capacitance) => {
                Ok(PhyBluetoothTxGainInitCompletion::TxCap(
                    crate::tx::power::bluetooth_tx_cap(self.timer, registers, capacitance, record),
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxDc => {
                // COPY: as the power's, the three Bluetooth rows (24 bytes)
                // into the completion.
                let mut place = crate::tx::dc_offset::TxDc::UNMEASURED;
                Ok(PhyBluetoothTxGainInitCompletion::TxDc(
                    crate::tx::dc_offset::tx_dc::<D, _>(
                        self.timer,
                        registers,
                        crate::tx::dc_offset::PhyTxDcMode::Bluetooth,
                        &mut place,
                        record,
                        WaitSite::TxDcOffset,
                    )
                    .map(|written| written.place().power_detector_rows()),
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxPower(binding) => {
                Ok(PhyBluetoothTxGainInitCompletion::TxPower(
                    self.complete_bluetooth_tx_power(binding, registers, record)
                        .await?,
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxDcPwdet { parameters } => {
                // COPY: the rows in and out of this frame's place (24 bytes
                // each way), as the Bluetooth step's machine carries them.
                let mut place =
                    crate::tx::dc_offset::TxDc::with_power_detector_rows(parameters.dco);
                Ok(PhyBluetoothTxGainInitCompletion::TxDcPwdet(
                    calibration::tx_dc_pwdet::<D, _, _>(
                        self.timer,
                        registers,
                        &mut place,
                        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Bluetooth,
                        &mut crate::tx::sar::Unwatched,
                        record,
                    )?
                    .map(|total_measurements| {
                        crate::tx::dc_power_detector::PhyTxDcPwdetOutcome {
                            dco: place.power_detector_rows(),
                            total_measurements,
                        }
                    }),
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::ForceTxRx(force) => {
                crate::analog::pbus::force_txrx::<D, _>(self.timer, registers, force);
                Ok(PhyBluetoothTxGainInitCompletion::TxRxForced(force))
            }
            PhyBluetoothTxGainInitExternalBinding::Publish(binding) => {
                Ok(binding.execute_target(registers))
            }
        }
    }

    async fn select_channel_hal<P, O: PhyTargetObserver>(
        &self,
        state: &mut PhyState,
        request: ChannelRequest,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
    ) -> Result<(), PhyTargetPortError> {
        match channel::channel::<D, _, _, _>(
            self.timer,
            channel,
            observer,
            state,
            crate::analog::pbus::PhyForceTxRxDepth::OUTERMOST,
            request,
        ) {
            Ok(()) => Ok(()),
            Err(_failure) => Err(PhyTargetPortError::UnexpectedBinding),
        }
    }

    async fn switch_channel_hal_with_mac_restart<P, O: PhyTargetObserver>(
        &self,
        state: &mut PhyState,
        request: ChannelRequest,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
    ) -> Result<(), PhyTargetPortError> {
        with_mac_stopped::<D, _, _>(self.timer, channel, async |channel| {
            self.select_channel_hal(state, request, channel, observer)
                .await
        })
        .await
    }

    async fn complete_rf(
        &self,
        binding: PhyColdExternalBinding,
        registers: &mut impl SharedPhyContext,
        record: &mut PhyRecord,
    ) -> Result<PhyRfInitPrefixCompletion, PhyTargetPortError> {
        match binding {
            PhyColdExternalBinding::I2cConfiguration(operation) => Ok(
                PhyRfInitPrefixCompletion::I2cConfigured(crate::analog::i2c::i2c_configuration(
                    self.timer,
                    registers,
                    operation,
                    record,
                    WaitSite::ColdI2cConfiguration,
                )),
            ),
            PhyColdExternalBinding::OpenI2cXpd => Ok(PhyRfInitPrefixCompletion::OpenI2cXpd(
                crate::analog::i2c::open_i2c_xpd::<D, _>(
                    self.timer,
                    registers,
                    record,
                    WaitSite::ColdOpenI2c,
                )
                .await?,
            )),
            PhyColdExternalBinding::AdcRate(rate) => Ok(PhyRfInitPrefixCompletion::AdcRate(
                crate::analog::i2c::adc_rate(
                    self.timer,
                    registers,
                    rate,
                    record,
                    WaitSite::ColdI2cConfiguration,
                ),
            )),
            PhyColdExternalBinding::RcCalibration => Ok(PhyRfInitPrefixCompletion::RcCalibration(
                crate::analog::i2c::rc_calibration::<D, _>(
                    self.timer,
                    registers,
                    record,
                    WaitSite::ColdRcCalibration,
                )
                .await?,
            )),
            PhyColdExternalBinding::FilterDcap(parameters) => Ok(
                PhyRfInitPrefixCompletion::FilterDcap(crate::analog::i2c::filter_dcap(
                    self.timer,
                    registers,
                    parameters,
                    record,
                    WaitSite::ColdI2cConfiguration,
                )),
            ),
            PhyColdExternalBinding::Read(read) => Ok(PhyRfInitPrefixCompletion::Read(
                crate::analog::i2c::prefix_read(
                    self.timer,
                    registers,
                    read,
                    record,
                    WaitSite::ColdI2cConfiguration,
                ),
            )),
            PhyColdExternalBinding::I2cInit1(parameter) => Ok(PhyRfInitPrefixCompletion::I2cInit1(
                crate::analog::i2c::i2c_init1(
                    self.timer,
                    registers,
                    parameter,
                    record,
                    WaitSite::ColdI2cConfiguration,
                ),
            )),
            PhyColdExternalBinding::RfpllChargePump => {
                Ok(PhyRfInitPrefixCompletion::RfpllChargePump(
                    crate::analog::i2c::rfpll_charge_pump::<D, _>(
                        self.timer,
                        registers,
                        record,
                        WaitSite::ColdChargePump,
                    ),
                ))
            }
            PhyColdExternalBinding::Mmio(binding) => binding
                .execute_target(registers, || {
                    D::settle(
                        self.timer,
                        oer_chips_esp32s31_hal::radio::phy::temperature::SAR_I2C_RESET_SETTLE,
                    );
                })
                .map_err(|error| match error {
                    crate::calibration::cold::PhyColdLoweringError::HardwareRestoreInvariant => {
                        PhyTargetPortError::HardwareInvariant
                    }
                    crate::calibration::cold::PhyColdLoweringError::UnsupportedAction => {
                        PhyTargetPortError::UnexpectedBinding
                    }
                }),
            PhyColdExternalBinding::PbusClear => Ok(PhyRfInitPrefixCompletion::PbusClear(
                crate::analog::pbus::PhyPbusClearOutcome::of(
                    crate::analog::pbus::pbus_clear::<D, _>(
                        self.timer,
                        registers,
                        record,
                        WaitSite::ColdPbusClear,
                    ),
                ),
            )),
            PhyColdExternalBinding::CrystalDuty(parameters) => {
                Ok(PhyRfInitPrefixCompletion::XtalDuty(
                    crate::analog::crystal_duty::crystal_duty::<D, _>(
                        self.timer,
                        registers,
                        parameters,
                        record,
                        WaitSite::CrystalDuty,
                    ),
                ))
            }
            PhyColdExternalBinding::ChannelFrequencyInit(request) => {
                Ok(PhyRfInitPrefixCompletion::ChannelFrequency(
                    crate::analog::frequency::channel_frequency_init::<D, _>(
                        self.timer, registers, request, record,
                    ),
                ))
            }
            PhyColdExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                binding
                    .into_elapsed_completion()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)
            }
        }
    }
}

impl<'a, P, R, D, T, O> TargetPhyRegisterPort<'a, P, R, D, T, O> {
    /// Bind the complete target port to disjoint platform and PHY borrows.
    pub fn new(platform: &'a mut P, registers: &'a mut R, timer: &'a T, observer: O) -> Self {
        Self {
            platform,
            registers,
            observer,
            counters: PhyTargetPortCounters::default(),
            timer,
            short: PhantomData,
        }
    }

    /// Snapshot operation counts without releasing the radio borrow.
    pub const fn counters(&self) -> PhyTargetPortCounters {
        self.counters
    }
}

impl<
    P,
    R: PhyInitializationAccess,
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    O: PhyTargetObserver,
> PhyRegisterPort for TargetPhyRegisterPort<'_, P, R, D, T, O>
{
    type Error = PhyTargetPortError;

    async fn baseband<'a>(
        &'a mut self,
        state: &'a mut PhyState,
        channel: ChannelRequest,
    ) -> Result<Result<(), crate::calibration::baseband::PhyBbInitFailure>, Self::Error> {
        let result = baseband::baseband(
            &TargetCompleter::<D, T>::new(self.timer),
            self.registers,
            &mut self.observer,
            state,
            channel,
        )
        .await?;
        if result.is_ok() {
            self.counters.baseband_operations = self.counters.baseband_operations.saturating_add(1);
        }
        Ok(result)
    }

    async fn complete<'b>(
        &'b mut self,
        binding: PhyRegisterExternalBinding,
        record: &'b mut PhyRecord,
    ) -> Result<PhyRegisterCompletion, Self::Error> {
        match binding {
            PhyRegisterExternalBinding::Mmio(binding) => {
                self.counters.mmio = self.counters.mmio.saturating_add(1);
                Ok(PhyRegisterCompletion::Mmio(
                    binding.execute_target(self.platform, self.registers),
                ))
            }
            PhyRegisterExternalBinding::ForceTxRx(force) => {
                crate::analog::pbus::force_txrx::<D, _>(self.timer, self.registers, force);
                Ok(PhyRegisterCompletion::TxRxForced(force))
            }
            PhyRegisterExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                self.counters.delays = self.counters.delays.saturating_add(1);
                Ok(binding.into_completion())
            }
            PhyRegisterExternalBinding::ResetSample(binding) => {
                self.counters.reset_samples = self.counters.reset_samples.saturating_add(1);
                Ok(binding.execute_target(self.registers))
            }
            PhyRegisterExternalBinding::Rf(binding) => {
                if self.counters.rf_operations >= RF_OPERATION_LIMIT {
                    Err(PhyTargetPortError::RfOperationLimit)
                } else {
                    let completion = TargetCompleter::<D, T>::new(self.timer)
                        .complete_rf(binding, self.registers, record)
                        .await?;
                    self.counters.rf_operations = self.counters.rf_operations.saturating_add(1);
                    Ok(PhyRegisterCompletion::Rf(completion))
                }
            }
            PhyRegisterExternalBinding::Temperature => Ok(PhyRegisterCompletion::Temperature(
                crate::analog::temperature::temperature(
                    self.timer,
                    self.registers,
                    record,
                    WaitSite::RegistrationTemperature,
                ),
            )),
            // The final read, one transaction of the analog bus: its value,
            // or the deadline its wait ran out at, which the registration
            // answers with its own failure.
            PhyRegisterExternalBinding::FinalI2c(byte) => Ok(
                match oer_chips_esp32s31_hal::peripherals::analog_bus::read_byte(
                    oer_chips_esp32s31_hal::radio::phy::registers::analog_master(self.registers),
                    byte,
                    crate::executor::wait::poll::observed(
                        self.timer,
                        crate::executor::wait::Polled::BusCommand,
                    ),
                ) {
                    Ok(value) => PhyRegisterCompletion::FinalI2cRead {
                        address: byte.address(),
                        value,
                    },
                    Err(_) => PhyRegisterCompletion::FinalI2cDeadlineExceeded {
                        address: byte.address(),
                    },
                },
            ),
        }
    }
}

/// Select a PHY channel with the same finite target contract used by cold
/// registration, through a temporary borrow of the complete HAL owner.
///
/// The raw state is not a registration proof, so this entry stays inside the
/// crate; callers select channels through the concurrent domain.
pub(crate) async fn select_phy_channel_with_hal<D: PhyShortDelay, P, O: PhyTargetObserver>(
    timer: &(impl Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally),
    state: &mut PhyState,
    request: ChannelRequest,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), PhyTargetPortError> {
    TargetCompleter::<D, _>::new(timer)
        .select_channel_hal(state, request, channel, observer)
        .await
}

/// Stop, retune and restart through a temporary borrow of the HAL owner.
pub(crate) async fn switch_phy_channel_with_hal_and_mac_restart<
    D: PhyShortDelay,
    P,
    O: PhyTargetObserver,
>(
    timer: &(impl Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally),
    state: &mut PhyState,
    request: ChannelRequest,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), PhyTargetPortError> {
    TargetCompleter::<D, _>::new(timer)
        .switch_channel_hal_with_mac_restart(state, request, channel, observer)
        .await
}
