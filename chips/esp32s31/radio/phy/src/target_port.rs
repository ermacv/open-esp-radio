//! Complete ESP32-S31 target port for the recovered PHY transitions.
//!
//! This module owns the target-side composition of the individual PHY state
//! machines. Runtime RX/TX calibration executes synchronously after physical
//! admission; asynchronous time remains available to longer registration,
//! tracking and lifecycle edges. Applications inject timing capabilities and
//! an optional observer; they must not reconstruct the recovered hardware
//! contract.

use crate::executor::wait::{Kind, PhyShortDelay, Polled, delay, delay_observed, polled};
use oer_portable_cooperate::CooperativeTimer as Timer;

use core::marker::PhantomData;

pub mod calibration;
pub mod rfpll;
mod step;

use crate::{
    HARDWARE_EDGE_LIMIT, PhyParamTrackingRunError, PhyRegisterRunError,
    analog::i2c::{PhyRfInitPrefixAction, PhyRfInitPrefixCompletion},
    calibration::{
        baseband::{PhyBbExternalBinding, PhyBbInitCompletion},
        bluetooth::{
            PhyBluetoothTxGainInitCompletion, PhyBluetoothTxGainInitExternalBinding,
            PhyBluetoothTxPowerCompletion, PhyBluetoothTxPowerExternalBinding,
        },
        cold::{
            PhyColdExternalBinding, PhyColdI2cAction, PhyColdI2cError, PhyColdI2cObservation,
            PhyColdObservationRequest,
        },
        estimator::{PhyDcIqCompletion, PhyDcIqExternalBinding},
        registration::{
            PhyCalibrationIdentity, PhyRegisterCompletion, PhyRegisterExternalBinding,
            PhyRegisterOutcome, PhyRegisterTransition,
        },
    },
    channel::{
        PhyChipChannelAction, PhyChipChannelCompletion, PhyChipChannelExternalBinding,
        PhyChipChannelFailure, PhyChipChannelOutcome, PhyChipChannelRequest,
        PhyChipChannelTransition, PhyWifiTxGainImage, PhyWifiTxGainRequest,
    },
    executor::{
        PhyCalibrationTrackingPort, PhyParamTrackingPort, PhyRegisterPort,
        run_phy_calibration_tracking, run_phy_param_tracking, run_phy_register,
    },
    record::{PhyRecord, WaitSite},
    rx::{
        dc_offset::{PhyRxDcoCompletion, PhyRxDcoExternalBinding},
        iq::{
            PhyRxIqCoverCompletion, PhyRxIqCoverExternalBinding, PhyRxIqDataCompletion,
            PhyRxIqDataExternalBinding, PhyRxIqEstimatorCompletion,
            PhyRxIqEstimatorExternalBinding, PhyRxIqGainCompletion, PhyRxIqGainExternalBinding,
            PhyRxIqInitCompletion, PhyRxIqInitExternalBinding, PhyRxIqRfCalibrationCompletion,
            PhyRxIqRfCalibrationExternalBinding,
        },
        saturation::{PhyRxSaturationCompletion, PhyRxSaturationExternalBinding},
    },
    state::{PhyCalibrationCache, PhyState},
    target_executor::{
        PhyTargetPortError, complete_bluetooth_i2c, complete_channel_i2c, complete_final_i2c,
        complete_rxiq_adjusted_tx_i2c, complete_rxiq_gain_i2c, complete_rxiq_init_i2c,
        complete_tx_power_i2c, complete_txiq_init_i2c, read_i2c_direct, write_i2c_direct,
    },
    tracking::parameters::PhyParamTrackingTransition,
    tracking::{
        calibration::{
            PhyCalibrationTrackingAction, PhyCalibrationTrackingCompletion,
            PhyCalibrationTrackingExternalBinding, PhyCalibrationTxDcPwdetTransition,
        },
        parameters::{
            PhyParamTrackingAction, PhyParamTrackingCalibrationTransition,
            PhyParamTrackingCompletion, PhyParamTrackingOutcome, PhyParamTrackingRfpllTransition,
        },
    },
    tx::{
        calibration::{
            PhyPowerAttenuationCompletion, PhyPowerAttenuationExternalBinding,
            PhyToneSarCompletion, PhyToneSarExternalBinding, PhyTxCalibrationEnvironmentCompletion,
            PhyTxCalibrationEnvironmentExternalBinding, PhyTxCapCompletion,
            PhyTxCapExternalBinding, PhyTxCapSearchCompletion, PhyTxCapSearchExternalBinding,
        },
        dc_offset::{PhyTxDcAction, PhyTxDcCompletion, PhyTxDcExternalBinding},
        dc_power_detector::{
            PhyTxDcPwdetCompletion, PhyTxDcPwdetExternalBinding, PhyTxDcPwdetSearchCompletion,
            PhyTxDcPwdetSearchExternalBinding,
        },
        iq::{
            PhyTxIqCalibrationCompletion, PhyTxIqCalibrationExternalBinding,
            PhyTxIqCoverCompletion, PhyTxIqCoverExternalBinding, PhyTxIqInitCompletion,
            PhyTxIqInitExternalBinding, PhyTxIqLinearPowerCompletion,
            PhyTxIqLinearPowerExternalBinding, PhyTxIqLoopbackCompletion,
            PhyTxIqLoopbackExternalBinding, PhyTxIqMisPowerCompletion,
            PhyTxIqMisPowerExternalBinding,
        },
        power::{
            PhyPowerControlPointCompletion, PhyPowerControlPointExternalBinding,
            PhyTxPowerCompletion, PhyTxPowerExternalBinding,
        },
        power_detector::{PhyPwdetCompletion, PhyPwdetExternalBinding},
    },
};

mod owner;
pub use owner::{
    ChannelFailure, CloseFailure, PhyParts, Registered, RegistrationFailure, RfClosed, RfOpen,
    TrackingFailure, WakeFailure, close, disable_wifi_rx, enable_wifi_rx, register, select_channel,
    switch_channel, track, wake,
};
mod domain;
pub use domain::{PhyRegisterConfig, PhyRegisterFailed};

mod radio_lifecycle;
pub(crate) use radio_lifecycle::PhyRfCloseTemperatureFailure;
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

pub(crate) const CHANNEL_READY_SAMPLE_LIMIT: u32 = 10_000;
const RF_OPERATION_LIMIT: u32 = 100_000;
const MAC_CHANNEL_SETTLE_US: u64 = 20;
const MAC_CHANNEL_IDLE_SETTLE_US: u64 = 5;

/// A semantic checkpoint exposed to target diagnostics without exporting raw
/// MMIO or application logging into the driver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRfBoundary {
    BeforeRfInit,
    AfterPbusClear,
    BeforeI2cMasterRegisterInit,
    BeforePowerDetectorRegisterInit,
    BeforeFrontEndRegisterInit,
    BeforeTemperatureSensorReadInit,
    BeforeTxPowerControlBackgroundInit,
    BeforeChannelFrequencyInit,
}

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
    #[cfg(feature = "radio-health")]
    const OBSERVE_HEALTH: bool = false;
    #[cfg(feature = "radio-health")]
    fn pwdet_completed(&mut self, _observation: crate::tracking::observation::health::Pwdet) {}
    fn rfpll_engine_trace(
        &mut self,
    ) -> Option<&mut crate::tracking::observation::RfpllEngineTrace> {
        None
    }
    const OBSERVE_ENGINE_POLLS: bool = false;
    fn channel_action_completed(
        &mut self,
        _action: u8,
        _timing: &crate::tracking::observation::EngineTiming,
        _entries: [u8; 2],
    ) {
    }
    fn engine_completed(
        &mut self,
        _operation: crate::tracking::observation::Operation,
        _timing: crate::tracking::observation::EngineTiming,
    ) {
    }
    fn power_gain_completed(
        &mut self,
        _operation: crate::tracking::observation::Operation,
        _timing: crate::tracking::observation::GainTiming,
    ) {
    }
    const OBSERVE_DELAYS: bool = false;
    /// Include sensor age at RFPLL entry; disabled observers add no clock read.
    const OBSERVE_RFPLL_AGE: bool = false;
    fn tx_wait(
        &mut self,
        _scope: crate::executor::wait::tx::Scope,
        _kind: crate::executor::wait::Kind,
        _event: crate::executor::wait::Event,
    ) {
    }
    fn tx_sar_ready(&mut self, _ready: bool) {}
    /// One completed or expired readiness wait, measured after the 2-us settle.
    fn tx_sar_wait(&mut self, _elapsed_micros: u64, _observations: u16, _ready: bool) {}
    /// Emitted only after the thermal child restores control and commits state.
    fn rfpll_completed(&mut self, _observation: crate::tracking::rfpll::Observation) {}
    /// Emitted only after the sensor child commits its observed temperature.
    fn temperature_completed(
        &mut self,
        _outcome: crate::analog::temperature::PhyTemperatureOutcome,
    ) {
    }

    fn dcode_wait(
        &mut self,
        _scope: crate::executor::wait::Scope,
        _kind: crate::executor::wait::Kind,
        _event: crate::executor::wait::Event,
    ) {
    }

    /// Emitted once after a terminally successful RX-gain child. The child
    /// performs no diagnostic clock reads while accumulating these counts.
    fn rx_gain_execution(&mut self, _execution: crate::tracking::observation::RxGainExecution) {}

    fn tracking_operation(
        &mut self,
        _operation: crate::tracking::observation::Operation,
        _event: crate::tracking::observation::Event,
    ) {
    }
    fn operation_started(&mut self) {}
    fn operation_completed(&mut self) {}
    fn channel_frequency_ready_timed_out(&mut self, _samples: u32) {}
    fn channel_tx_gain(&mut self, _request: PhyWifiTxGainRequest, _image: PhyWifiTxGainImage) {}
    fn channel_completed(&mut self, _outcome: PhyChipChannelOutcome, _operations: u32) {}
    fn channel_failed(&mut self, _failure: PhyChipChannelFailure, _operations: u32) {}
    fn mac_channel_restarted(&mut self, _channel_or_frequency: u16, _cbw: u8, _link: u8) {}
    fn tx_dc_entry(&mut self) {}
    fn tx_dc_comparator(&mut self, _gain_index: u8, _iteration: u8, _comparator_high: [bool; 2]) {}
    fn power_detector_sample(
        &mut self,
        _measurement_index: u8,
        _sample_index: u8,
        _sample_value: u16,
    ) {
    }
    fn rf_boundary(&mut self, _boundary: PhyRfBoundary) {}
}

/// Observer used by production integrations which need no diagnostic side
/// channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPhyTargetObserver;

impl PhyTargetObserver for NoopPhyTargetObserver {}

/// Operation counts produced by one PHY registration run.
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

/// Complete target port for the bounded periodic-calibration parent.
///
/// It reuses the same leaf completer as cold registration, so periodic DCODE,
/// RX gain, channel, TXDC and gain publication cannot drift into a second
/// hardware implementation.
pub struct TargetPhyCalibrationTrackingPort<'a, 'l, P, D, T, O = NoopPhyTargetObserver> {
    platform: &'a mut P,
    physical: &'a mut oer_chips_esp32s31_hal::radio::domain::PhyLoan<'l>,
    observer: &'a mut O,
    timer: &'a T,
    short: PhantomData<D>,
}

/// Complete target port for one affine outer periodic-tracking request.
pub struct TargetPhyParamTrackingPort<'a, 'l, P, D, T, O = NoopPhyTargetObserver> {
    platform: &'a mut P,
    physical: &'a mut oer_chips_esp32s31_hal::radio::domain::PhyLoan<'l>,
    observer: O,
    timer: &'a T,
    short: PhantomData<D>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetPhyParamTrackingError {
    Run(PhyParamTrackingRunError<PhyParamTrackingPortError>),
}

/// How one child of a periodic parameter-tracking request failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyParamTrackingPortError {
    /// A step of the request itself or of one of its leaf children.
    Step(PhyTargetPortError),
    /// The calibration-tracking child failed with its own error.
    CalibrationTracking(crate::executor::PhyCalibrationTrackingRunError<PhyTargetPortError>),
}

impl From<PhyTargetPortError> for PhyParamTrackingPortError {
    fn from(error: PhyTargetPortError) -> Self {
        Self::Step(error)
    }
}

impl oer_portable_diagnostics::DiagnosticPath for PhyParamTrackingPortError {
    fn push_path(&self, path: &mut oer_portable_diagnostics::DiagPath) {
        match self {
            Self::Step(error) => {
                path.name("Step");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
            Self::CalibrationTracking(error) => {
                path.name("CalibrationTracking");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
        }
    }
}

impl oer_portable_diagnostics::DiagnosticPath for TargetPhyParamTrackingError {
    fn push_path(&self, path: &mut oer_portable_diagnostics::DiagPath) {
        match self {
            Self::Run(error) => {
                path.name("Run");
                oer_portable_diagnostics::DiagnosticPath::push_path(error, path);
            }
        }
    }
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
    async fn complete_tx_calibration_environment(
        &self,
        binding: PhyTxCalibrationEnvironmentExternalBinding,
        registers: &mut impl SharedPhyContext,
        record: &mut PhyRecord,
    ) -> Result<PhyTxCalibrationEnvironmentCompletion, PhyTargetPortError> {
        match binding {
            PhyTxCalibrationEnvironmentExternalBinding::Mmio(binding) => {
                Ok(binding.execute_target(registers))
            }
            PhyTxCalibrationEnvironmentExternalBinding::Pbus(binding) => {
                Ok(crate::analog::pbus::force_for_parent(
                    self.timer,
                    registers,
                    binding,
                    record,
                    WaitSite::TxCalibrationEnvironment,
                ))
            }
            PhyTxCalibrationEnvironmentExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
        }
    }

    async fn complete_tone_sar(
        &self,
        binding: PhyToneSarExternalBinding,
        registers: &mut impl SharedPhyAccess,
    ) -> Result<PhyToneSarCompletion, PhyTargetPortError> {
        self.complete_tone_sar_with(binding, registers, |_, micros| {
            delay::<D, _>(self.timer, Kind::Settle, micros)
        })
        .await
    }

    async fn complete_tone_sar_with<
        F: core::future::Future<Output = Result<(), crate::executor::wait::PhyWaitRefused>>,
    >(
        &self,
        binding: PhyToneSarExternalBinding,
        registers: &mut impl SharedPhyAccess,
        mut delay: impl FnMut(crate::tx::calibration::PhyToneSarDelayPhase, u64) -> F,
    ) -> Result<PhyToneSarCompletion, PhyTargetPortError> {
        match binding {
            PhyToneSarExternalBinding::Mmio(binding) => Ok(polled(
                self.timer,
                Polled::ToneSarReady,
                || binding.execute_target(registers),
                |completion| match completion {
                    PhyToneSarCompletion::ReadySampled { ready, .. } => Some((1, *ready)),
                    _ => None,
                },
            )),
            PhyToneSarExternalBinding::Timer(binding) => {
                let micros = binding.micros();
                let phase = binding.phase();
                delay(phase, u64::from(micros)).await?;
                Ok(binding.into_completion())
            }
        }
    }

    async fn complete_power_control_point(
        &self,
        binding: PhyPowerControlPointExternalBinding,
        registers: &mut impl SharedPhyAccess,
    ) -> Result<PhyPowerControlPointCompletion, PhyTargetPortError> {
        match binding {
            PhyPowerControlPointExternalBinding::Mmio(binding) => {
                Ok(binding.execute_target(registers))
            }
            PhyPowerControlPointExternalBinding::ToneSar(binding) => {
                let completion = self.complete_tone_sar(binding, registers).await?;
                Ok(PhyPowerControlPointCompletion::ToneSar(completion))
            }
        }
    }

    async fn complete_tx_power(
        &self,
        binding: PhyTxPowerExternalBinding,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyTxPowerCompletion, PhyTargetPortError> {
        match binding {
            PhyTxPowerExternalBinding::Environment(binding) => {
                Ok(PhyTxPowerCompletion::Environment(
                    self.complete_tx_calibration_environment(binding, registers, record)
                        .await?,
                ))
            }
            PhyTxPowerExternalBinding::Rfpll(frequency) => Ok(PhyTxPowerCompletion::Rfpll(
                crate::analog::rfpll::set_table_frequency::<D, _>(
                    self.timer,
                    registers,
                    frequency,
                    record,
                    WaitSite::TxPowerFrequency,
                ),
            )),
            PhyTxPowerExternalBinding::I2c(binding) => {
                complete_tx_power_i2c(binding, registers, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await
            }
            PhyTxPowerExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyTxPowerExternalBinding::ToneSar(binding) => {
                let completion = self.complete_tone_sar(binding, registers).await?;
                Ok(PhyTxPowerCompletion::ToneSar(completion))
            }
            PhyTxPowerExternalBinding::Point(binding) => Ok(PhyTxPowerCompletion::Point(
                self.complete_power_control_point(binding, registers)
                    .await?,
            )),
        }
    }

    async fn complete_bluetooth_tx_power(
        &self,
        binding: PhyBluetoothTxPowerExternalBinding,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyBluetoothTxPowerCompletion, PhyTargetPortError> {
        match binding {
            PhyBluetoothTxPowerExternalBinding::I2c(binding) => {
                complete_bluetooth_i2c::<D>(self.timer, binding, registers).await
            }
            PhyBluetoothTxPowerExternalBinding::Prepare(binding) => {
                Ok(PhyBluetoothTxPowerCompletion::Prepare(
                    self.complete_tx_calibration_environment(binding, registers, record)
                        .await?,
                ))
            }
            PhyBluetoothTxPowerExternalBinding::Cleanup(binding) => {
                Ok(PhyBluetoothTxPowerCompletion::Cleanup(
                    self.complete_tx_calibration_environment(binding, registers, record)
                        .await?,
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
            PhyBluetoothTxPowerExternalBinding::Calibration(binding) => {
                Ok(PhyBluetoothTxPowerCompletion::Calibration(
                    self.complete_tx_power(binding, registers, record).await?,
                ))
            }
        }
    }

    async fn complete_bluetooth_tx_gain<O: PhyTargetObserver>(
        &self,
        binding: PhyBluetoothTxGainInitExternalBinding,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        observer: &mut O,
        record: &mut PhyRecord,
    ) -> Result<PhyBluetoothTxGainInitCompletion, PhyTargetPortError> {
        match binding {
            PhyBluetoothTxGainInitExternalBinding::Rfpll(request) => {
                Ok(PhyBluetoothTxGainInitCompletion::Rfpll(
                    crate::analog::rfpll::set_frequency::<D, _>(
                        self.timer,
                        registers,
                        request,
                        record,
                        WaitSite::BluetoothTxGainFrequency,
                    ),
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxCap(binding) => {
                Ok(PhyBluetoothTxGainInitCompletion::TxCap(
                    self.complete_tx_power(binding, registers, record).await?,
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxDc(binding) => {
                Ok(PhyBluetoothTxGainInitCompletion::TxDc(
                    self.complete_tx_dc(binding, registers, observer, record)
                        .await?,
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxPower(binding) => {
                Ok(PhyBluetoothTxGainInitCompletion::TxPower(
                    self.complete_bluetooth_tx_power(binding, registers, record)
                        .await?,
                ))
            }
            PhyBluetoothTxGainInitExternalBinding::TxDcPwdet(binding) => {
                Ok(PhyBluetoothTxGainInitCompletion::TxDcPwdet(
                    self.complete_tx_dc_pwdet(binding, registers, record)
                        .await?,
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

    async fn complete_power_attenuation(
        &self,
        binding: PhyPowerAttenuationExternalBinding,
        registers: &mut impl SharedPhyContext,
    ) -> Result<PhyPowerAttenuationCompletion, PhyTargetPortError> {
        match binding {
            PhyPowerAttenuationExternalBinding::Mmio(binding) => {
                Ok(binding.execute_target(registers))
            }
            PhyPowerAttenuationExternalBinding::ToneSar(binding) => {
                let completion = self.complete_tone_sar(binding, registers).await?;
                Ok(PhyPowerAttenuationCompletion::ToneSar(completion))
            }
        }
    }

    async fn complete_tx_cap_search<P>(
        &self,
        binding: PhyTxCapSearchExternalBinding,
        _platform: &mut P,
        registers: &mut (impl SharedPhyAccess + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyTxCapSearchCompletion, PhyTargetPortError> {
        match binding {
            PhyTxCapSearchExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyTxCapSearchExternalBinding::Field(value) => {
                crate::analog::i2c::write_field(
                    self.timer,
                    registers,
                    value,
                    record,
                    WaitSite::TxCalibrationField,
                )
                .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                Ok(PhyTxCapSearchCompletion::FieldWritten)
            }
            PhyTxCapSearchExternalBinding::ToneSar(binding) => {
                let completion = self.complete_tone_sar(binding, registers).await?;
                Ok(PhyTxCapSearchCompletion::ToneSar(completion))
            }
        }
    }

    async fn complete_tx_cap<P>(
        &self,
        binding: PhyTxCapExternalBinding,
        platform: &mut P,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyTxCapCompletion, PhyTargetPortError> {
        match binding {
            PhyTxCapExternalBinding::Environment(binding) => Ok(PhyTxCapCompletion::Environment(
                self.complete_tx_calibration_environment(binding, registers, record)
                    .await?,
            )),
            PhyTxCapExternalBinding::Rfpll(frequency) => Ok(PhyTxCapCompletion::Rfpll(
                crate::analog::rfpll::set_table_frequency::<D, _>(
                    self.timer,
                    registers,
                    frequency,
                    record,
                    WaitSite::TxCapFrequency,
                ),
            )),
            PhyTxCapExternalBinding::Field(value) => {
                crate::analog::i2c::write_field(
                    self.timer,
                    registers,
                    value,
                    record,
                    WaitSite::TxCalibrationField,
                )
                .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                Ok(PhyTxCapCompletion::FieldWritten)
            }
            PhyTxCapExternalBinding::Attenuation(binding) => Ok(PhyTxCapCompletion::Attenuation(
                self.complete_power_attenuation(binding, registers).await?,
            )),
            PhyTxCapExternalBinding::Search(binding) => Ok(PhyTxCapCompletion::Search(
                self.complete_tx_cap_search(binding, platform, registers, record)
                    .await?,
            )),
        }
    }

    async fn complete_tx_dc_pwdet_search<O: PhyTargetObserver>(
        &self,
        binding: PhyTxDcPwdetSearchExternalBinding,
        registers: &mut impl SharedPhyAccess,
        observer: &ObserverSlot<'_, O>,
        record: &mut PhyRecord,
    ) -> Result<PhyTxDcPwdetSearchCompletion, PhyTargetPortError> {
        use crate::executor::wait::{Kind, tx::Scope};
        let delay = |scope, kind, micros| {
            delay_observed::<D, _>(self.timer, kind, micros, O::OBSERVE_DELAYS, move |event| {
                observer.with(|observer| observer.tx_wait(scope, kind, event))
            })
        };
        match binding {
            PhyTxDcPwdetSearchExternalBinding::Pbus(binding) => {
                Ok(crate::analog::pbus::force_for_parent(
                    self.timer,
                    registers,
                    binding,
                    record,
                    WaitSite::TxDcPowerDetectorSearch,
                ))
            }
            PhyTxDcPwdetSearchExternalBinding::Timer(binding) => {
                delay(Scope::Search, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyTxDcPwdetSearchExternalBinding::ToneSar(binding) => {
                let completion = self
                    .complete_tone_sar_with(binding, registers, |phase, micros| {
                        let scope = match phase {
                            crate::tx::calibration::PhyToneSarDelayPhase::ToneArmed => Scope::Tone,
                            crate::tx::calibration::PhyToneSarDelayPhase::SarTriggered => {
                                Scope::Sar
                            }
                        };
                        delay(scope, Kind::Settle, micros)
                    })
                    .await?;
                if let PhyToneSarCompletion::ReadySampled { ready, .. } = completion {
                    observer.with(|observer| observer.tx_sar_ready(ready));
                }
                Ok(PhyTxDcPwdetSearchCompletion::ToneSar(completion))
            }
        }
    }

    async fn complete_tx_dc_pwdet(
        &self,
        binding: PhyTxDcPwdetExternalBinding,
        registers: &mut impl SharedPhyContext,
        record: &mut PhyRecord,
    ) -> Result<PhyTxDcPwdetCompletion, PhyTargetPortError> {
        let mut observer = NoopPhyTargetObserver;
        self.complete_tx_dc_pwdet_with(
            binding,
            registers,
            &ObserverSlot::new(&mut observer),
            record,
        )
        .await
    }

    async fn complete_tx_dc_pwdet_with<O: PhyTargetObserver>(
        &self,
        binding: PhyTxDcPwdetExternalBinding,
        registers: &mut impl SharedPhyContext,
        observer: &ObserverSlot<'_, O>,
        record: &mut PhyRecord,
    ) -> Result<PhyTxDcPwdetCompletion, PhyTargetPortError> {
        use crate::executor::wait::{Kind, tx::Scope};
        let delay = |scope, kind, micros| {
            delay_observed::<D, _>(self.timer, kind, micros, O::OBSERVE_DELAYS, move |event| {
                observer.with(|observer| observer.tx_wait(scope, kind, event))
            })
        };
        match binding {
            PhyTxDcPwdetExternalBinding::Mmio(binding) => binding
                .execute_target(registers)
                .map_err(|_| PhyTargetPortError::HardwareInvariant),
            PhyTxDcPwdetExternalBinding::Pbus(binding) => {
                Ok(crate::analog::pbus::force_for_parent(
                    self.timer,
                    registers,
                    binding,
                    record,
                    WaitSite::TxDcPowerDetector,
                ))
            }
            PhyTxDcPwdetExternalBinding::Timer(binding) => {
                delay(Scope::Root, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyTxDcPwdetExternalBinding::Search(binding) => Ok(PhyTxDcPwdetCompletion::Search(
                self.complete_tx_dc_pwdet_search(binding, registers, observer, record)
                    .await?,
            )),
        }
    }

    async fn complete_txiq_linear_power(
        &self,
        binding: PhyTxIqLinearPowerExternalBinding,
        registers: &mut impl SharedPhyAccess,
    ) -> Result<PhyTxIqLinearPowerCompletion, PhyTargetPortError> {
        match binding {
            PhyTxIqLinearPowerExternalBinding::ToneSar(binding) => {
                Ok(PhyTxIqLinearPowerCompletion::ToneSar(
                    self.complete_tone_sar(binding, registers).await?,
                ))
            }
        }
    }

    async fn complete_txiq_mis_power(
        &self,
        binding: PhyTxIqMisPowerExternalBinding,
        registers: &mut impl SharedPhyAccess,
    ) -> Result<PhyTxIqMisPowerCompletion, PhyTargetPortError> {
        match binding {
            PhyTxIqMisPowerExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyTxIqMisPowerExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyTxIqMisPowerExternalBinding::LinearPower(binding) => {
                Ok(PhyTxIqMisPowerCompletion::LinearPower(
                    self.complete_txiq_linear_power(binding, registers).await?,
                ))
            }
        }
    }

    async fn complete_txiq_cover(
        &self,
        binding: PhyTxIqCoverExternalBinding,
        registers: &mut impl SharedPhyAccess,
    ) -> Result<PhyTxIqCoverCompletion, PhyTargetPortError> {
        match binding {
            PhyTxIqCoverExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyTxIqCoverExternalBinding::MisPower(binding) => Ok(PhyTxIqCoverCompletion::MisPower(
                self.complete_txiq_mis_power(binding, registers).await?,
            )),
        }
    }

    async fn complete_txiq_loopback<P>(
        &self,
        binding: PhyTxIqLoopbackExternalBinding,
        _platform: &mut P,
        registers: &mut (impl SharedPhyAccess + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyTxIqLoopbackCompletion, PhyTargetPortError> {
        match binding {
            PhyTxIqLoopbackExternalBinding::Field(value) => {
                crate::analog::i2c::write_field(
                    self.timer,
                    registers,
                    value,
                    record,
                    WaitSite::TxIqField,
                )
                .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)?;
                Ok(PhyTxIqLoopbackCompletion::FieldWritten)
            }
            PhyTxIqLoopbackExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
        }
    }

    async fn complete_txiq_calibration<P>(
        &self,
        binding: PhyTxIqCalibrationExternalBinding,
        platform: &mut P,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyTxIqCalibrationCompletion, PhyTargetPortError> {
        match binding {
            PhyTxIqCalibrationExternalBinding::Mmio(binding) => binding
                .execute_target(registers)
                .map_err(|_| PhyTargetPortError::HardwareInvariant),
            PhyTxIqCalibrationExternalBinding::Loopback(binding) => {
                Ok(PhyTxIqCalibrationCompletion::Loopback(
                    self.complete_txiq_loopback(binding, platform, registers, record)
                        .await?,
                ))
            }
            PhyTxIqCalibrationExternalBinding::Pbus(binding) => {
                Ok(crate::analog::pbus::force_for_parent(
                    self.timer,
                    registers,
                    binding,
                    record,
                    WaitSite::TxIq,
                ))
            }
            PhyTxIqCalibrationExternalBinding::Environment(binding) => {
                Ok(PhyTxIqCalibrationCompletion::Environment(
                    self.complete_tx_calibration_environment(binding, registers, record)
                        .await?,
                ))
            }
            PhyTxIqCalibrationExternalBinding::PowerAttenuation(binding) => {
                Ok(PhyTxIqCalibrationCompletion::PowerAttenuation(
                    self.complete_power_attenuation(binding, registers).await?,
                ))
            }
            PhyTxIqCalibrationExternalBinding::Cover(binding) => {
                Ok(PhyTxIqCalibrationCompletion::Cover(
                    self.complete_txiq_cover(binding, registers).await?,
                ))
            }
        }
    }

    async fn complete_txiq<P>(
        &self,
        binding: PhyTxIqInitExternalBinding,
        platform: &mut P,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyTxIqInitCompletion, PhyTargetPortError> {
        match binding {
            PhyTxIqInitExternalBinding::Rfpll(request) => Ok(PhyTxIqInitCompletion::Rfpll(
                crate::analog::rfpll::set_frequency::<D, _>(
                    self.timer,
                    registers,
                    request,
                    record,
                    WaitSite::TxIqInitFrequency,
                ),
            )),
            PhyTxIqInitExternalBinding::I2c(binding) => {
                complete_txiq_init_i2c(binding, registers, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await
            }
            PhyTxIqInitExternalBinding::Calibration(binding) => {
                Ok(PhyTxIqInitCompletion::Calibration(
                    self.complete_txiq_calibration(binding, platform, registers, record)
                        .await?,
                ))
            }
            PhyTxIqInitExternalBinding::Temperature => Ok(PhyTxIqInitCompletion::Temperature(
                crate::analog::temperature::temperature(
                    self.timer,
                    registers,
                    record,
                    WaitSite::TxIqTemperature,
                ),
            )),
        }
    }

    async fn complete_dc_iq(
        &self,
        binding: PhyDcIqExternalBinding,
        registers: &mut impl SharedPhyAccess,
    ) -> Result<PhyDcIqCompletion, PhyTargetPortError> {
        match binding {
            PhyDcIqExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyDcIqExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyDcIqExternalBinding::Readiness(binding) => Ok(polled(
                self.timer,
                Polled::DcIqReadiness,
                || {
                    binding.observe_with(HARDWARE_EDGE_LIMIT, || {
                        crate::calibration::estimator::sample_readiness_target(registers)
                    })
                },
                |completion| match completion {
                    PhyDcIqCompletion::ReadinessObserved { snapshot, .. } => {
                        Some((1, snapshot.ready))
                    }
                    _ => None,
                },
            )),
        }
    }

    async fn complete_rx_dco(
        &self,
        binding: PhyRxDcoExternalBinding,
        registers: &mut impl SharedPhyAccess,
        record: &mut PhyRecord,
    ) -> Result<PhyRxDcoCompletion, PhyTargetPortError> {
        match binding {
            PhyRxDcoExternalBinding::Mmio(binding) => binding
                .execute_target(registers)
                .map_err(|_| PhyTargetPortError::HardwareInvariant),
            PhyRxDcoExternalBinding::Pbus(binding) => Ok(crate::analog::pbus::force_for_parent(
                self.timer,
                registers,
                binding,
                record,
                WaitSite::RxDcOffset,
            )),
            PhyRxDcoExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyRxDcoExternalBinding::DcIq(binding) => Ok(PhyRxDcoCompletion::DcIq(
                self.complete_dc_iq(binding, registers).await?,
            )),
        }
    }

    async fn complete_rxiq_estimator(
        &self,
        binding: PhyRxIqEstimatorExternalBinding,
        registers: &mut impl SharedPhyContext,
    ) -> Result<PhyRxIqEstimatorCompletion, PhyTargetPortError> {
        match binding {
            PhyRxIqEstimatorExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyRxIqEstimatorExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyRxIqEstimatorExternalBinding::Readiness(binding) => {
                if binding.samples() >= HARDWARE_EDGE_LIMIT {
                    Ok(binding.into_timeout_completion())
                } else {
                    delay::<D, _>(self.timer, Kind::Completion, 1).await?;
                    Ok(binding.execute_target(registers))
                }
            }
        }
    }

    async fn complete_rxiq_cover(
        &self,
        binding: PhyRxIqCoverExternalBinding,
        registers: &mut impl SharedPhyContext,
    ) -> Result<PhyRxIqCoverCompletion, PhyTargetPortError> {
        match binding {
            PhyRxIqCoverExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyRxIqCoverExternalBinding::Estimator(binding) => {
                Ok(PhyRxIqCoverCompletion::Estimator(
                    self.complete_rxiq_estimator(binding, registers).await?,
                ))
            }
        }
    }

    async fn complete_rxiq_rf_calibration(
        &self,
        binding: PhyRxIqRfCalibrationExternalBinding,
        registers: &mut impl SharedPhyContext,
    ) -> Result<PhyRxIqRfCalibrationCompletion, PhyTargetPortError> {
        match binding {
            PhyRxIqRfCalibrationExternalBinding::Mmio(binding) => {
                Ok(binding.execute_target(registers))
            }
            PhyRxIqRfCalibrationExternalBinding::Cover(binding) => {
                Ok(PhyRxIqRfCalibrationCompletion::Cover(
                    self.complete_rxiq_cover(binding, registers).await?,
                ))
            }
        }
    }

    async fn complete_rxiq_data(
        &self,
        binding: PhyRxIqDataExternalBinding,
        registers: &mut impl SharedPhyContext,
    ) -> Result<PhyRxIqDataCompletion, PhyTargetPortError> {
        match binding {
            PhyRxIqDataExternalBinding::Calibration(binding) => {
                Ok(PhyRxIqDataCompletion::Calibration(
                    self.complete_rxiq_rf_calibration(binding, registers)
                        .await?,
                ))
            }
        }
    }

    async fn complete_rxiq_gain<P>(
        &self,
        binding: PhyRxIqGainExternalBinding,
        _platform: &mut P,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyRxIqGainCompletion, PhyTargetPortError> {
        match binding {
            PhyRxIqGainExternalBinding::Pbus(binding) => Ok(crate::analog::pbus::force_for_parent(
                self.timer,
                registers,
                binding,
                record,
                WaitSite::RxIqGain,
            )),
            PhyRxIqGainExternalBinding::I2c(binding) => {
                complete_rxiq_gain_i2c(binding, registers, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await
            }
            PhyRxIqGainExternalBinding::AdjustTx(binding) => Ok(PhyRxIqGainCompletion::AdjustTx(
                complete_rxiq_adjusted_tx_i2c(binding, registers, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await?,
            )),
            PhyRxIqGainExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyRxIqGainExternalBinding::Dco(binding) => Ok(PhyRxIqGainCompletion::Dco(
                self.complete_rx_dco(binding, registers, record).await?,
            )),
            PhyRxIqGainExternalBinding::Estimator(binding) => Ok(PhyRxIqGainCompletion::Estimator(
                self.complete_rxiq_estimator(binding, registers).await?,
            )),
            PhyRxIqGainExternalBinding::Data(binding) => Ok(PhyRxIqGainCompletion::Data(
                self.complete_rxiq_data(binding, registers).await?,
            )),
        }
    }

    async fn complete_rxiq<P>(
        &self,
        binding: PhyRxIqInitExternalBinding,
        platform: &mut P,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        record: &mut PhyRecord,
    ) -> Result<PhyRxIqInitCompletion, PhyTargetPortError> {
        match binding {
            PhyRxIqInitExternalBinding::Rfpll(request) => Ok(PhyRxIqInitCompletion::Rfpll(
                crate::analog::rfpll::set_frequency::<D, _>(
                    self.timer,
                    registers,
                    request,
                    record,
                    WaitSite::RxIqInitFrequency,
                ),
            )),
            PhyRxIqInitExternalBinding::I2c(binding) => {
                complete_rxiq_init_i2c(binding, registers, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await
            }
            PhyRxIqInitExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyRxIqInitExternalBinding::Pbus(binding) => Ok(crate::analog::pbus::force_for_parent(
                self.timer,
                registers,
                binding,
                record,
                WaitSite::RxIqInit,
            )),
            PhyRxIqInitExternalBinding::Loopback(binding) => Ok(PhyRxIqInitCompletion::Loopback(
                self.complete_txiq_loopback(binding, platform, registers, record)
                    .await?,
            )),
            PhyRxIqInitExternalBinding::Gain(binding) => Ok(PhyRxIqInitCompletion::Gain(
                self.complete_rxiq_gain(binding, platform, registers, record)
                    .await?,
            )),
            PhyRxIqInitExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
        }
    }

    async fn complete_rx_saturation(
        &self,
        binding: PhyRxSaturationExternalBinding,
        registers: &mut impl SharedPhyContext,
        record: &mut PhyRecord,
    ) -> Result<PhyRxSaturationCompletion, PhyTargetPortError> {
        match binding {
            PhyRxSaturationExternalBinding::Mmio(binding) => Ok(binding.execute_target(registers)),
            PhyRxSaturationExternalBinding::Pbus(binding) => {
                Ok(crate::analog::pbus::force_for_parent(
                    self.timer,
                    registers,
                    binding,
                    record,
                    WaitSite::RxSaturation,
                ))
            }
            PhyRxSaturationExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyRxSaturationExternalBinding::Sample(binding) => {
                Ok(binding.execute_target(registers))
            }
        }
    }

    async fn complete_channel<P, O: PhyTargetObserver>(
        &self,
        binding: PhyChipChannelExternalBinding,
        platform: &mut P,
        registers: &mut (impl SharedPhyAccess + crate::executor::step::Registers),
        observer: &mut O,
        record: &mut PhyRecord,
    ) -> Result<PhyChipChannelCompletion, PhyTargetPortError> {
        match binding {
            PhyChipChannelExternalBinding::Mmio(binding) => match binding.action() {
                PhyChipChannelAction::AwaitFrequencyReadyEdge { samples, .. }
                    if samples >= CHANNEL_READY_SAMPLE_LIMIT =>
                {
                    observer.channel_frequency_ready_timed_out(samples);
                    Ok(PhyChipChannelCompletion::FrequencyReadyTimedOut)
                }
                _ => Ok(binding.execute_target(platform, registers)),
            },
            PhyChipChannelExternalBinding::Temperature => Ok(
                PhyChipChannelCompletion::Temperature(crate::analog::temperature::temperature(
                    self.timer,
                    registers,
                    record,
                    WaitSite::ChannelTemperature,
                )),
            ),
            PhyChipChannelExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyChipChannelExternalBinding::I2c(binding) => {
                complete_channel_i2c(binding, registers, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await
            }
            PhyChipChannelExternalBinding::TxGain(binding) => {
                let request = binding.request();
                let completion = binding.execute();
                if let PhyChipChannelCompletion::TxGainCalculated { image, .. } = completion {
                    observer.channel_tx_gain(request, image);
                }
                Ok(completion)
            }
            PhyChipChannelExternalBinding::ForceTxRx(force) => {
                crate::analog::pbus::force_txrx::<D, _>(self.timer, registers, force);
                Ok(PhyChipChannelCompletion::TxRxForced(force))
            }
        }
    }

    async fn complete_channel_hal<P, O: PhyTargetObserver>(
        &self,
        binding: PhyChipChannelExternalBinding,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
        record: &mut PhyRecord,
    ) -> Result<PhyChipChannelCompletion, PhyTargetPortError> {
        match binding {
            PhyChipChannelExternalBinding::Mmio(binding) => match binding.action() {
                PhyChipChannelAction::AwaitFrequencyReadyEdge { samples, .. }
                    if samples >= CHANNEL_READY_SAMPLE_LIMIT =>
                {
                    observer.channel_frequency_ready_timed_out(samples);
                    Ok(PhyChipChannelCompletion::FrequencyReadyTimedOut)
                }
                _ => Ok(binding.execute_channel_hal(channel)),
            },
            PhyChipChannelExternalBinding::Temperature => Ok(
                PhyChipChannelCompletion::Temperature(crate::analog::temperature::temperature(
                    self.timer,
                    channel,
                    record,
                    WaitSite::ChannelTemperature,
                )),
            ),
            PhyChipChannelExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyChipChannelExternalBinding::I2c(binding) => {
                complete_channel_i2c(binding, channel, |kind, micros| {
                    delay::<D, _>(self.timer, kind, micros)
                })
                .await
            }
            PhyChipChannelExternalBinding::TxGain(binding) => {
                let request = binding.request();
                let completion = binding.execute();
                if let PhyChipChannelCompletion::TxGainCalculated { image, .. } = completion {
                    observer.channel_tx_gain(request, image);
                }
                Ok(completion)
            }
            PhyChipChannelExternalBinding::ForceTxRx(force) => {
                crate::analog::pbus::force_txrx::<D, _>(self.timer, channel, force);
                Ok(PhyChipChannelCompletion::TxRxForced(force))
            }
        }
    }

    async fn select_channel_hal<P, O: PhyTargetObserver>(
        &self,
        state: &mut PhyState,
        channel_or_frequency: u16,
        cbw: u8,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
    ) -> Result<(), PhyTargetPortError> {
        let mut transition = PhyChipChannelTransition::new(PhyChipChannelRequest {
            channel_or_frequency,
            cbw,
            parameters: state.channel_parameters(),
        });

        for operation in 0..RF_OPERATION_LIMIT {
            match transition.action() {
                PhyChipChannelAction::Complete(outcome) => {
                    state.apply_channel_outcome(outcome);
                    observer.channel_completed(outcome, operation);
                    return Ok(());
                }
                PhyChipChannelAction::Failed(failure) => {
                    observer.channel_failed(failure, operation);
                    return Err(PhyTargetPortError::UnexpectedBinding);
                }
                action => {
                    let binding = PhyChipChannelExternalBinding::lower(action)
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                    let completion = self
                        .complete_channel_hal(binding, channel, observer, state.record_mut())
                        .await?;
                    transition
                        .advance(completion)
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                }
            }
        }

        Err(PhyTargetPortError::RfOperationLimit)
    }

    async fn switch_channel_hal_with_mac_restart<P, O: PhyTargetObserver>(
        &self,
        state: &mut PhyState,
        channel_or_frequency: u16,
        cbw: u8,
        channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
        observer: &mut O,
    ) -> Result<(), PhyTargetPortError> {
        channel.request_mac_stop();
        delay::<D, _>(self.timer, Kind::Settle, MAC_CHANNEL_SETTLE_US).await?;
        for _ in 0..RF_OPERATION_LIMIT {
            if channel.mac_active_state() == 0 {
                delay::<D, _>(self.timer, Kind::Settle, MAC_CHANNEL_IDLE_SETTLE_US).await?;
                self.select_channel_hal(state, channel_or_frequency, cbw, channel, observer)
                    .await?;
                let regdma_link = channel.restart_mac();
                observer.mac_channel_restarted(channel_or_frequency, cbw, regdma_link);
                return Ok(());
            }
            delay::<D, _>(self.timer, Kind::Completion, 1).await?;
        }
        Err(PhyTargetPortError::HardwareEdgeTimedOut)
    }

    async fn complete_tx_dc<O: PhyTargetObserver>(
        &self,
        binding: PhyTxDcExternalBinding,
        registers: &mut impl SharedPhyContext,
        observer: &mut O,
        record: &mut PhyRecord,
    ) -> Result<PhyTxDcCompletion, PhyTargetPortError> {
        match binding {
            PhyTxDcExternalBinding::Mmio(binding) => {
                if binding.action() == PhyTxDcAction::ConfigurePbusDebugMode {
                    observer.tx_dc_entry();
                }
                let completion = binding.execute_target(registers);
                if let PhyTxDcCompletion::ComparatorsRead {
                    gain_index,
                    iteration,
                    comparator_high,
                } = completion
                {
                    observer.tx_dc_comparator(gain_index, iteration, comparator_high);
                }
                Ok(completion)
            }
            PhyTxDcExternalBinding::Ready(binding) => {
                Ok(binding.execute_target(registers, self.timer))
            }
            PhyTxDcExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyTxDcExternalBinding::Pbus(binding) => Ok(crate::analog::pbus::force_for_parent(
                self.timer,
                registers,
                binding,
                record,
                WaitSite::TxDcOffset,
            )),
        }
    }

    async fn complete_pwdet<O: PhyTargetObserver>(
        &self,
        binding: PhyPwdetExternalBinding,
        registers: &mut impl SharedPhyContext,
        observer: &mut O,
        record: &mut PhyRecord,
    ) -> Result<PhyPwdetCompletion, PhyTargetPortError> {
        #[cfg(feature = "radio-health")]
        let health_start = if O::OBSERVE_HEALTH {
            self.timer.now().as_micros()
        } else {
            0
        };
        match binding {
            PhyPwdetExternalBinding::Mmio(binding) => {
                let completion = binding.execute_target(registers);
                if let PhyPwdetCompletion::SarSampled {
                    measurement_index,
                    sample_index,
                    value,
                    ..
                } = completion
                {
                    observer.power_detector_sample(measurement_index, sample_index, value);
                }
                #[cfg(feature = "radio-health")]
                self.observe_pwdet(observer, health_start, completion);
                Ok(completion)
            }
            PhyPwdetExternalBinding::Ready(binding) => {
                let completion = polled(
                    self.timer,
                    Polled::PwdetReady,
                    || binding.execute_target(registers, self.timer),
                    |completion| match completion {
                        PhyPwdetCompletion::SarReadyObserved {
                            not_ready_samples, ..
                        } => Some((u32::from(*not_ready_samples).saturating_add(1), true)),
                        PhyPwdetCompletion::SarReadyDeadlineElapsed { .. } => Some((0, false)),
                        _ => None,
                    },
                );
                #[cfg(feature = "radio-health")]
                self.observe_pwdet(observer, health_start, completion);
                Ok(completion)
            }
            PhyPwdetExternalBinding::Timer(binding) => {
                delay::<D, _>(self.timer, Kind::Settle, u64::from(binding.micros())).await?;
                Ok(binding.into_completion())
            }
            PhyPwdetExternalBinding::Pbus(binding) => Ok(crate::analog::pbus::force_for_parent(
                self.timer,
                registers,
                binding,
                record,
                WaitSite::TxPowerDetector,
            )),
        }
    }

    async fn complete_baseband<P, O: PhyTargetObserver>(
        &self,
        binding: PhyBbExternalBinding,
        platform: &mut P,
        registers: &mut (impl PhyInitializationAccess + crate::executor::step::Registers),
        observer: &mut O,
        record: &mut PhyRecord,
    ) -> Result<PhyBbInitCompletion, PhyTargetPortError> {
        match binding {
            PhyBbExternalBinding::Mmio(binding) => {
                Ok(PhyBbInitCompletion::Mmio(binding.execute_target(registers)))
            }
            PhyBbExternalBinding::TxDc(binding) => Ok(PhyBbInitCompletion::TxDc(
                self.complete_tx_dc(binding, registers, observer, record)
                    .await?,
            )),
            PhyBbExternalBinding::Pwdet(binding) => Ok(PhyBbInitCompletion::Pwdet(
                self.complete_pwdet(binding, registers, observer, record)
                    .await?,
            )),
            PhyBbExternalBinding::TxCap(binding) => Ok(PhyBbInitCompletion::TxCap(
                self.complete_tx_cap(binding, platform, registers, record)
                    .await?,
            )),
            PhyBbExternalBinding::Temperature(pass) => Ok(PhyBbInitCompletion::Temperature(
                crate::analog::temperature::temperature(
                    self.timer,
                    registers,
                    record,
                    match pass {
                        crate::calibration::baseband::PhyBbTemperaturePass::First => {
                            WaitSite::BasebandTemperatureFirst
                        }
                        crate::calibration::baseband::PhyBbTemperaturePass::Second => {
                            WaitSite::BasebandTemperatureSecond
                        }
                    },
                ),
            )),
            PhyBbExternalBinding::TxPower(binding) => Ok(PhyBbInitCompletion::TxPower(
                self.complete_tx_power(binding, registers, record).await?,
            )),
            PhyBbExternalBinding::TxDcPwdet(binding) => Ok(PhyBbInitCompletion::TxDcPwdet(
                self.complete_tx_dc_pwdet(binding, registers, record)
                    .await?,
            )),
            PhyBbExternalBinding::Dcode => {
                Ok(PhyBbInitCompletion::Dcode(crate::analog::dcode::dcode::<
                    D,
                    _,
                >(
                    self.timer,
                    registers,
                    record,
                    WaitSite::BasebandDcode,
                )))
            }
            PhyBbExternalBinding::TxIq(binding) => Ok(PhyBbInitCompletion::TxIq(
                self.complete_txiq(binding, platform, registers, record)
                    .await?,
            )),
            PhyBbExternalBinding::TxCfr(binding) => Ok(PhyBbInitCompletion::TxCfr(
                binding.execute_target(registers),
            )),
            PhyBbExternalBinding::BluetoothTxGain(binding) => {
                Ok(PhyBbInitCompletion::BluetoothTxGain(
                    self.complete_bluetooth_tx_gain(binding, registers, observer, record)
                        .await?,
                ))
            }
            PhyBbExternalBinding::PbusMemory(parameters) => {
                crate::analog::pbus::memory::pbus_memory(registers, parameters);
                Ok(PhyBbInitCompletion::PbusMemoryProgrammed)
            }
            PhyBbExternalBinding::RxIq(binding) => Ok(PhyBbInitCompletion::RxIq(
                self.complete_rxiq(binding, platform, registers, record)
                    .await?,
            )),
            PhyBbExternalBinding::RxSaturation(binding) => Ok(PhyBbInitCompletion::RxSaturation(
                self.complete_rx_saturation(binding, registers, record)
                    .await?,
            )),
            PhyBbExternalBinding::Channel(binding) => Ok(PhyBbInitCompletion::Channel(
                self.complete_channel(binding, platform, registers, observer, record)
                    .await?,
            )),
        }
    }

    async fn complete_rf<O: PhyTargetObserver>(
        &self,
        binding: PhyColdExternalBinding,
        registers: &mut (impl SharedPhyContext + crate::executor::step::Registers),
        observer: &mut O,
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
            PhyColdExternalBinding::I2c(mut binding) => {
                for _ in 0..HARDWARE_EDGE_LIMIT {
                    match binding.action() {
                        PhyColdI2cAction::StartRead { .. }
                        | PhyColdI2cAction::StartWrite { .. } => {
                            match binding.start_target(registers) {
                                Ok(()) => {}
                                Err(PhyColdI2cError::BusyAtStart) => {
                                    delay::<D, _>(self.timer, Kind::BusBusy, 1).await?
                                }
                                Err(_) => return Err(PhyTargetPortError::UnexpectedBinding),
                            }
                        }
                        PhyColdI2cAction::AwaitReadCompletionEdge { .. }
                        | PhyColdI2cAction::AwaitWriteCompletionEdge { .. } => {
                            delay::<D, _>(self.timer, Kind::Completion, 1).await?;
                            match binding
                                .observe_target_edge(registers)
                                .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
                            {
                                PhyColdI2cObservation::EdgeConsumed
                                | PhyColdI2cObservation::StillPending => {}
                            }
                        }
                        PhyColdI2cAction::Complete(_) => {
                            return binding
                                .into_completion()
                                .map_err(|_| PhyTargetPortError::UnexpectedBinding);
                        }
                    }
                }
                Err(PhyTargetPortError::HardwareEdgeTimedOut)
            }
            PhyColdExternalBinding::Mmio(binding) => {
                let boundary = match binding.outer_action() {
                    PhyRfInitPrefixAction::ConfigureFeBbClock => Some(PhyRfBoundary::BeforeRfInit),
                    PhyRfInitPrefixAction::ConfigureI2cClockSelection => {
                        Some(PhyRfBoundary::AfterPbusClear)
                    }
                    PhyRfInitPrefixAction::ConfigureI2cMasterRegisters => {
                        Some(PhyRfBoundary::BeforeI2cMasterRegisterInit)
                    }
                    PhyRfInitPrefixAction::ConfigurePowerDetectorRegisters => {
                        Some(PhyRfBoundary::BeforePowerDetectorRegisterInit)
                    }
                    PhyRfInitPrefixAction::ConfigureFrontEndRegisters => {
                        Some(PhyRfBoundary::BeforeFrontEndRegisterInit)
                    }
                    PhyRfInitPrefixAction::ConfigureTemperatureSensorRead => {
                        Some(PhyRfBoundary::BeforeTemperatureSensorReadInit)
                    }
                    PhyRfInitPrefixAction::ConfigureTxPowerControlBackground => {
                        Some(PhyRfBoundary::BeforeTxPowerControlBackgroundInit)
                    }
                    _ => None,
                };
                if let Some(boundary) = boundary {
                    observer.rf_boundary(boundary);
                }
                binding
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
                        _ => PhyTargetPortError::UnexpectedBinding,
                    })
            }
            PhyColdExternalBinding::Observation(binding) => {
                if binding.outer_action() == PhyRfInitPrefixAction::CaptureChannelFrequencyControl {
                    observer.rf_boundary(PhyRfBoundary::BeforeChannelFrequencyInit);
                }
                match binding.request() {
                    PhyColdObservationRequest::ObserveDcIqReadiness {
                        readiness_samples, ..
                    }
                    | PhyColdObservationRequest::ObserveSignalPowerReadiness {
                        readiness_samples,
                        ..
                    } if readiness_samples >= HARDWARE_EDGE_LIMIT => binding
                        .into_timeout_completion()
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding),
                    PhyColdObservationRequest::ObserveDcIqReadiness { .. }
                    | PhyColdObservationRequest::ObserveSignalPowerReadiness { .. } => {
                        delay::<D, _>(self.timer, Kind::Completion, 1).await?;
                        binding
                            .execute_target(registers)
                            .map_err(|_| PhyTargetPortError::UnexpectedBinding)
                    }
                    _ => binding
                        .execute_target(registers)
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding),
                }
            }
            PhyColdExternalBinding::Pbus(binding) => crate::analog::pbus::force_for_parent(
                self.timer,
                registers,
                binding,
                record,
                WaitSite::ColdForceTest,
            )
            .map_err(|_| PhyTargetPortError::UnexpectedBinding),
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
            PhyColdExternalBinding::CrystalDutyFrequency(request) => {
                Ok(PhyColdExternalBinding::crystal_duty_frequency(
                    crate::analog::rfpll::set_frequency::<D, _>(
                        self.timer,
                        registers,
                        request,
                        record,
                        WaitSite::CrystalDutyFrequency,
                    ),
                ))
            }
            PhyColdExternalBinding::ChannelFrequencyInit(request) => {
                observer.rf_boundary(PhyRfBoundary::BeforeChannelFrequencyInit);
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

    async fn run_calibration_tx_dc_pwdet<O: PhyTargetObserver>(
        &self,
        mut child: PhyCalibrationTxDcPwdetTransition,
        physical: &mut oer_chips_esp32s31_hal::radio::domain::PhyLoan<'_>,
        observer: &ObserverSlot<'_, O>,
        record: &mut PhyRecord,
    ) -> Result<PhyCalibrationTrackingCompletion, PhyTargetPortError> {
        calibration::tx_dc_pwdet_init::<D, _>(
            child.transition_mut(),
            physical,
            observer,
            self.timer,
            record,
        )
        .await?;
        child
            .commit()
            .map_err(|_| PhyTargetPortError::UnexpectedBinding)
    }

    async fn run_param_rfpll<'a, O: PhyTargetObserver>(
        &'a self,
        mut child: PhyParamTrackingRfpllTransition<'a>,
        registers: &'a mut (impl SharedPhyAccess + crate::executor::step::Registers),
        grant: &'a mut impl PhyGrantProtectPort,
        observer: &'a mut O,
    ) -> Result<PhyParamTrackingCompletion, PhyTargetPortError> {
        let mut timing = crate::tracking::observation::EngineTiming::default();
        let sample_age_micros = O::OBSERVE_RFPLL_AGE
            .then(|| self.timer.now().as_micros())
            .and_then(|now| {
                match child
                    .state()
                    .temperature_observation()
                    .freshness(now, u64::MAX)
                {
                    crate::tracking::temperature::Freshness::Fresh { age_micros } => {
                        Some(age_micros)
                    }
                    _ => None,
                }
            });
        rfpll::envelope::<D, _>(
            self.timer,
            child.transition_mut(),
            registers,
            grant,
            observer,
        )?;
        if let Some(correction) = child.transition_mut().correction_mut() {
            {
                use crate::executor::step::{Job, drive, rfpll::Cursor};
                let mut job = Job::rfpll(Cursor::Correction(correction), self.timer.now())
                    .map_err(step::port_error)?;
                drive::<D, _, _>(
                    &mut job,
                    registers,
                    self.timer,
                    O::OBSERVE_ENGINE_POLLS.then_some(&mut timing),
                    observer.rfpll_engine_trace(),
                )
                .await
                .map_err(step::port_error)?;
            }
            child
                .transition_mut()
                .finish_correction()
                .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
            rfpll::envelope::<D, _>(
                self.timer,
                child.transition_mut(),
                registers,
                grant,
                observer,
            )?;
        }
        let crate::tracking::rfpll::thermal::Action::Complete(outcome) = child.action() else {
            return Err(PhyTargetPortError::UnexpectedBinding);
        };
        let request = child.request();
        let completion = child
            .commit()
            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
        observer.rfpll_completed(crate::tracking::rfpll::Observation {
            request,
            outcome,
            sample_age_micros,
        });
        if O::OBSERVE_ENGINE_POLLS {
            observer.engine_completed(crate::tracking::observation::Operation::Rfpll, timing);
        }
        Ok(completion)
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

impl<'a, 'l, P, D, T, O> TargetPhyCalibrationTrackingPort<'a, 'l, P, D, T, O> {
    pub fn new(
        platform: &'a mut P,
        physical: &'a mut oer_chips_esp32s31_hal::radio::domain::PhyLoan<'l>,
        timer: &'a T,
        observer: &'a mut O,
    ) -> Self {
        Self {
            platform,
            physical,
            timer,
            observer,
            short: PhantomData,
        }
    }
}
impl<'a, 'l, P, D, T, O> TargetPhyParamTrackingPort<'a, 'l, P, D, T, O> {
    pub fn new(
        platform: &'a mut P,
        physical: &'a mut oer_chips_esp32s31_hal::radio::domain::PhyLoan<'l>,
        timer: &'a T,
        observer: O,
    ) -> Self {
        Self {
            platform,
            physical,
            timer,
            observer,
            short: PhantomData,
        }
    }
}

impl<
    P,
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    O: PhyTargetObserver,
> PhyCalibrationTrackingPort for TargetPhyCalibrationTrackingPort<'_, '_, P, D, T, O>
{
    type Error = PhyTargetPortError;

    fn observe(
        &mut self,
        operation: crate::tracking::observation::Operation,
        event: crate::tracking::observation::Event,
    ) {
        self.observer.tracking_operation(operation, event);
    }

    async fn complete<'port, 'state>(
        &'port mut self,
        transition: &'port mut PhyParamTrackingCalibrationTransition<'state>,
    ) -> Result<PhyCalibrationTrackingCompletion, Self::Error> {
        self.observer.operation_started();
        let held_edge = crate::tracking::observation::calibration_hold_edge(
            transition.action(),
            transition.branch(),
        );
        let completion = match transition.action() {
            PhyCalibrationTrackingAction::SetGrantProtect { enabled } => {
                self.physical
                    .hardware_and_grant()
                    .1
                    .set_grant_protect(enabled)?;
                PhyCalibrationTrackingCompletion::GrantProtectSet { enabled }
            }
            PhyCalibrationTrackingAction::ClearPbus => transition
                .begin_pbus_clear()
                .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
                .run::<D, _>(
                    self.timer,
                    self.physical.hardware_mut(),
                    transition.record_mut(),
                ),
            PhyCalibrationTrackingAction::CalibrateDcode => {
                use crate::tracking::observation::{Event, Operation};
                self.observer
                    .tracking_operation(Operation::Dcode, Event::PollStarted);
                let completion = transition
                    .begin_dcode()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
                    .run::<D, _>(
                        self.timer,
                        self.physical.hardware_mut(),
                        transition.record_mut(),
                    );
                self.observer
                    .tracking_operation(Operation::Dcode, Event::PollReady);
                completion
            }
            PhyCalibrationTrackingAction::RecalibrateRxGain => {
                use crate::tracking::observation::{Event, Operation};
                let observer = ObserverSlot::new(&mut *self.observer);
                observer.with(|observer| {
                    observer.tracking_operation(Operation::RxGain, Event::PollStarted)
                });
                let mut timing = crate::tracking::observation::EngineTiming::default();
                let mut child = transition
                    .begin_rx_gain_recalibration()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                let result = calibration::rx_gain_init::<D, _>(
                    self.timer,
                    child.transition_mut(),
                    self.physical.hardware_mut(),
                    |operation, event| {
                        if operation.is_rx_gain_region() {
                            observer.with(|observer| observer.tracking_operation(operation, event));
                        }
                    },
                    |execution| observer.with(|observer| observer.rx_gain_execution(execution)),
                    O::OBSERVE_ENGINE_POLLS.then_some(&mut timing),
                    transition.record_mut(),
                )
                .await;
                if O::OBSERVE_ENGINE_POLLS {
                    observer.with(|observer| observer.engine_completed(Operation::RxGain, timing));
                }
                observer.with(|observer| {
                    observer.tracking_operation(Operation::RxGain, Event::PollReady)
                });
                result?;
                child
                    .commit()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
            }
            PhyCalibrationTrackingAction::RestoreChipChannel { .. } => {
                let mut child = transition
                    .begin_channel_restore()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                calibration::channel::<D, _, _, _>(
                    self.timer,
                    &mut child,
                    self.platform,
                    self.physical.hardware_mut(),
                    &mut *self.observer,
                    transition.record_mut(),
                )
                .await?;
                child
                    .commit()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
            }
            PhyCalibrationTrackingAction::ForceTxRxOff { .. } => transition
                .begin_force_txrx()
                .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
                .run::<D, _>(self.timer, self.physical.hardware_mut()),
            PhyCalibrationTrackingAction::CalibrateTxDcPwdet => {
                use crate::tracking::observation::{Event, Operation};
                let observer = ObserverSlot::new(&mut *self.observer);
                observer.with(|observer| {
                    observer.tracking_operation(Operation::TxDcPwdet, Event::PollStarted)
                });
                let result = TargetCompleter::<D, T>::new(self.timer)
                    .run_calibration_tx_dc_pwdet(
                        transition
                            .begin_tx_dc_pwdet()
                            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?,
                        self.physical,
                        &observer,
                        transition.record_mut(),
                    )
                    .await;
                observer.with(|observer| {
                    observer.tracking_operation(Operation::TxDcPwdet, Event::PollReady)
                });
                result?
            }
            PhyCalibrationTrackingAction::PublishWifiTxGain { .. } => transition
                .begin_tx_gain_publication()
                .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
                .execute_target(self.physical.hardware_mut()),
            PhyCalibrationTrackingAction::AwaitSoftwareFrequencySettle => {
                D::settle(self.timer, crate::executor::wait::SETTLE_TWO_MICROS);
                oer_chips_esp32s31_hal::radio::phy::frequency::observe_software_frequency_boundary(
                    self.physical.hardware_mut(),
                );
                crate::tracking::calibration::PhyCalibrationTrackingCompletion::SoftwareFrequencySettled
            }
            PhyCalibrationTrackingAction::SetForcedDigitalGain { .. }
            | PhyCalibrationTrackingAction::SetHardwareFrequencyControl { .. }
            | PhyCalibrationTrackingAction::ConfigureBasebandChannel { .. }
            | PhyCalibrationTrackingAction::DisableWifiBaseband
            | PhyCalibrationTrackingAction::EnableMacBaseband
            | PhyCalibrationTrackingAction::RestoreTxGainCompensation => {
                match transition
                    .lower_external()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
                {
                    PhyCalibrationTrackingExternalBinding::Register(binding) => {
                        binding.execute_target(self.physical.hardware_mut())
                    }
                    PhyCalibrationTrackingExternalBinding::MacBaseband(binding) => {
                        binding.execute_target(self.physical.hardware_mut())
                    }
                }
            }
            PhyCalibrationTrackingAction::Complete(_) | PhyCalibrationTrackingAction::Failed(_) => {
                return Err(PhyTargetPortError::UnexpectedBinding);
            }
        };
        if let Some((operation, event)) = held_edge {
            self.observer.tracking_operation(operation, event);
        }
        self.observer.operation_completed();
        Ok(completion)
    }
}

impl<
    P,
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    O: PhyTargetObserver,
> PhyParamTrackingPort for TargetPhyParamTrackingPort<'_, '_, P, D, T, O>
{
    type Error = PhyParamTrackingPortError;

    fn observe(
        &mut self,
        operation: crate::tracking::observation::Operation,
        event: crate::tracking::observation::Event,
    ) {
        self.observer.tracking_operation(operation, event);
    }

    async fn complete<'port>(
        &'port mut self,
        pending: &'port mut PhyParamTrackingTransition,
        state: &'port mut PhyState,
    ) -> Result<PhyParamTrackingCompletion, Self::Error> {
        self.observer.operation_started();
        let completion = match pending.action() {
            PhyParamTrackingAction::EnterCritical => PhyParamTrackingCompletion::EnteredCritical,
            PhyParamTrackingAction::ExitCritical => PhyParamTrackingCompletion::ExitedCritical,
            PhyParamTrackingAction::RfpllCapTrack { .. } => {
                let (registers, mut grant) = self.physical.hardware_and_grant();
                TargetCompleter::<D, T>::new(self.timer)
                    .run_param_rfpll(
                        pending
                            .begin_rfpll_cap_tracking(state)
                            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?,
                        registers,
                        &mut grant,
                        &mut self.observer,
                    )
                    .await?
            }
            PhyParamTrackingAction::WifiTxPowerTrack { .. } => {
                let operation =
                    crate::tracking::observation::Operation::parameter(pending.action())
                        .ok_or(PhyTargetPortError::UnexpectedBinding)?;
                let (result, timing, gain) =
                    crate::executor::step::power::run_param_tx_power::<D, _, _>(
                        self.timer,
                        pending
                            .begin_tx_power_tracking(state)
                            .map_err(|_| PhyTargetPortError::UnexpectedBinding)?,
                        self.physical.hardware_mut(),
                        O::OBSERVE_ENGINE_POLLS,
                    )
                    .await;
                if O::OBSERVE_ENGINE_POLLS {
                    self.observer.engine_completed(operation, timing);
                    self.observer.power_gain_completed(operation, gain);
                }
                result.map_err(step::port_error)?
            }
            PhyParamTrackingAction::CalibrationTrack { .. } => {
                let mut child = pending
                    .begin_calibration_tracking(state)
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                let mut port = TargetPhyCalibrationTrackingPort::<_, D, _, _>::new(
                    self.platform,
                    self.physical,
                    self.timer,
                    &mut self.observer,
                );
                run_phy_calibration_tracking(&mut child, &mut port)
                    .await
                    .map_err(PhyParamTrackingPortError::CalibrationTracking)?;
                child
                    .commit()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?
            }
            PhyParamTrackingAction::WifiI2cTrack => {
                crate::executor::step::wifi_i2c::run_param_wifi_i2c(
                    self.timer,
                    pending
                        .begin_wifi_i2c_tracking(state)
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?,
                    self.physical.hardware_mut(),
                )
                .map_err(step::port_error)?
            }
            PhyParamTrackingAction::TemperatureRead => {
                let (completion, outcome) = step::temperature(
                    self.timer,
                    pending
                        .begin_temperature_read(state)
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?,
                    self.physical.hardware_mut(),
                )?;
                self.observer.temperature_completed(outcome);
                completion
            }
            PhyParamTrackingAction::Complete(_) => {
                return Err(PhyTargetPortError::UnexpectedBinding.into());
            }
        };
        self.observer.operation_completed();
        Ok(completion)
    }
}

impl<
    P,
    R: PhyInitializationAccess + crate::executor::step::Registers,
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    O: PhyTargetObserver,
> PhyRegisterPort for TargetPhyRegisterPort<'_, P, R, D, T, O>
{
    type Error = PhyTargetPortError;

    async fn rx_gain<'b>(
        &'b mut self,
        program: &'b mut crate::rx::gain::RxProgram,
        record: &'b mut PhyRecord,
    ) -> Result<(), Self::Error> {
        self.observer.operation_started();
        let result = calibration::rx_gain_init::<D, _>(
            self.timer,
            program,
            self.registers,
            #[cfg(not(feature = "radio-health"))]
            |_, _| {},
            #[cfg(feature = "radio-health")]
            |operation, event| self.observer.tracking_operation(operation, event),
            |_| {},
            None,
            record,
        )
        .await;
        if result.is_ok() {
            self.counters.baseband_operations += 1;
            self.observer.operation_completed();
        }
        result
    }

    async fn complete<'b>(
        &'b mut self,
        binding: PhyRegisterExternalBinding,
        record: &'b mut PhyRecord,
    ) -> Result<PhyRegisterCompletion, Self::Error> {
        self.observer.operation_started();
        let result = match binding {
            PhyRegisterExternalBinding::Mmio(binding) => {
                self.counters.mmio += 1;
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
                self.counters.delays += 1;
                Ok(binding.into_completion())
            }
            PhyRegisterExternalBinding::ResetSample(binding) => {
                self.counters.reset_samples += 1;
                Ok(binding.execute_target(self.registers))
            }
            PhyRegisterExternalBinding::Rf(binding) => {
                if self.counters.rf_operations >= RF_OPERATION_LIMIT {
                    Err(PhyTargetPortError::RfOperationLimit)
                } else {
                    let completion = TargetCompleter::<D, T>::new(self.timer)
                        .complete_rf(binding, self.registers, &mut self.observer, record)
                        .await?;
                    self.counters.rf_operations += 1;
                    Ok(PhyRegisterCompletion::Rf(completion))
                }
            }
            PhyRegisterExternalBinding::Baseband(binding) => {
                let completion = TargetCompleter::<D, T>::new(self.timer)
                    .complete_baseband(
                        binding,
                        self.platform,
                        self.registers,
                        &mut self.observer,
                        record,
                    )
                    .await?;
                self.counters.baseband_operations += 1;
                Ok(PhyRegisterCompletion::Baseband(completion))
            }
            PhyRegisterExternalBinding::Temperature => Ok(PhyRegisterCompletion::Temperature(
                crate::analog::temperature::temperature(
                    self.timer,
                    self.registers,
                    record,
                    WaitSite::RegistrationTemperature,
                ),
            )),
            PhyRegisterExternalBinding::FinalI2c(binding) => {
                complete_final_i2c::<D>(self.timer, binding, self.registers).await
            }
        };
        if result.is_ok() {
            self.observer.operation_completed();
        }
        result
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
    channel_or_frequency: u16,
    cbw: u8,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), PhyTargetPortError> {
    TargetCompleter::<D, _>::new(timer)
        .select_channel_hal(state, channel_or_frequency, cbw, channel, observer)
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
    channel_or_frequency: u16,
    cbw: u8,
    channel: &mut oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal<'_, P>,
    observer: &mut O,
) -> Result<(), PhyTargetPortError> {
    TargetCompleter::<D, _>::new(timer)
        .switch_channel_hal_with_mac_restart(state, channel_or_frequency, cbw, channel, observer)
        .await
}

#[cfg(feature = "radio-health")]
impl<D: PhyShortDelay, T: Timer> TargetCompleter<'_, D, T> {
    fn observe_pwdet<O: PhyTargetObserver>(
        &self,
        observer: &mut O,
        started_micros: u64,
        completion: PhyPwdetCompletion,
    ) {
        if O::OBSERVE_HEALTH {
            if let Some(observation) = crate::tracking::observation::health::Pwdet::observed(
                started_micros,
                self.timer.now().as_micros(),
                completion,
            ) {
                observer.pwdet_completed(observation);
            }
        }
    }
}
