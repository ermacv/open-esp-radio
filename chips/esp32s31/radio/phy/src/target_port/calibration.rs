//! Complete calibration children on the admitted physical PHY partition.
//!
//! These executors borrow the existing maintenance capability. They neither
//! acquire radio access nor publish parent calibration state. A returned child
//! completion must still be accepted by its parent transition.

use super::{
    CHANNEL_READY_SAMPLE_LIMIT, PhyTargetObserver, PhyTargetPortError, RF_OPERATION_LIMIT,
};
use crate::{
    executor::wait::PhyShortDelay, tracking::calibration::PhyCalibrationChannelTransition,
};
use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;

fn short_settle<D: PhyShortDelay, K: oer_portable_settle::SettleCounter + ?Sized>(
    counter: &K,
    micros: u32,
) -> Result<(), PhyTargetPortError> {
    let limit = crate::executor::wait::short_limit::<D>(u64::from(micros))
        .ok_or(PhyTargetPortError::HardwareCapabilityUnavailable)?;
    D::settle(counter, limit);
    Ok(())
}

/// The TX DC through the power detector, whole, between the restore
/// slot's two fields prepared and restored: the slot is the HAL's. The
/// slot's capture holds `POWER_DETECTOR_TABLE_1` 7:0 and
/// `POWER_DETECTOR_CONTROL` 11:4, the preparation writes 0xf0 and 0x78
/// there, and the restore writes back what it captured. A refusal of the
/// restore is the answer over the procedure's: the restore refuses only
/// with no preparation pending, and this wrapper's own preparation is.
///
/// # Errors
///
/// [`PhyTargetPortError::HardwareInvariant`]: the slot refused its
/// preparation (the sensor not held, or another field kept), before any
/// write, or its restore, after the procedure, whose answer it replaces;
/// the procedure's own fault is the inner answer.
pub(crate) fn tx_dc_pwdet<
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: crate::tx::dc_power_detector::PhyTxDcPwdetParameters,
    mode: crate::tx::dc_power_detector::PhyTxDcPwdetMode,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
) -> Result<
    Result<crate::tx::dc_power_detector::PhyTxDcPwdetOutcome, crate::fault::PhyFault>,
    PhyTargetPortError,
> {
    use oer_chips_esp32s31_hal::radio::phy::power_detector;
    power_detector::prepare_txdc_calibration(registers)
        .map_err(|_| PhyTargetPortError::HardwareInvariant)?;
    let result = crate::tx::dc_power_detector::tx_dc_pwdet::<D, K, W>(
        counter,
        registers,
        parameters,
        mode,
        watch,
        record,
        crate::record::WaitSite::TxDcPowerDetector,
    );
    power_detector::restore_txdc_calibration(registers)
        .map_err(|_| PhyTargetPortError::HardwareInvariant)?;
    Ok(result)
}

/// The observer's conversions: each one the search's polls end, told as
/// [`PhyTargetObserver::tx_sar_wait`].
pub(crate) struct Conversions<'s, 'o, O>(pub(crate) &'s super::ObserverSlot<'o, O>);

impl<O: PhyTargetObserver> crate::tx::sar::Watch for Conversions<'_, '_, O> {
    const WATCHES: bool = true;
    fn conversion(&mut self, readiness: crate::tx::sar::Readiness) {
        self.0.with(|observer| {
            observer.tx_sar_wait(
                readiness.elapsed_micros,
                readiness.observations,
                readiness.ready,
            )
        });
    }
}

// Restore the operating channel without acquiring or releasing physical access.
pin_project_lite::pin_project! { struct Channel<F> { #[pin] inner: F } }
impl<F: core::future::Future<Output = Result<(), PhyTargetPortError>>> core::future::Future
    for Channel<F>
{
    type Output = Result<(), PhyTargetPortError>;
    #[inline(never)]
    fn poll(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Self::Output> {
        self.project().inner.poll(cx)
    }
}

pub fn channel<
    'a,
    D: PhyShortDelay + 'a,
    P: 'a,
    O: PhyTargetObserver + 'a,
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
>(
    clock: &'a T,
    child: &'a mut PhyCalibrationChannelTransition,
    _platform: &'a mut P,
    registers: &'a mut (impl SharedPhyAccess + crate::executor::step::Registers),
    observer: &'a mut O,
    record: &'a mut crate::record::PhyRecord,
) -> impl core::future::Future<Output = Result<(), PhyTargetPortError>> + 'a {
    Channel {
        inner: async move {
            use crate::{
                channel::PhyChipChannelCompletion as Done,
                executor::step::{Job, drive_calibration},
                tracking::observation::{EngineTiming, Operation},
            };
            let mut timing = EngineTiming::default();
            for _ in 0..RF_OPERATION_LIMIT {
                if child.is_terminal() {
                    if O::OBSERVE_ENGINE_POLLS {
                        observer.engine_completed(Operation::ChannelRestore, timing);
                    }
                    return Ok(());
                }
                let action = if O::OBSERVE_ENGINE_POLLS {
                    channel_action_tag(child)
                } else {
                    0
                };
                let lowered = child
                    .lower_external()
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                if let crate::channel::PhyChipChannelExternalBinding::Temperature = lowered {
                    // The temperature read runs whole, beside the engine.
                    child
                        .advance(Done::Temperature(crate::analog::temperature::temperature(
                            clock,
                            registers,
                            record,
                            crate::record::WaitSite::ChannelTemperature,
                        )))
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                    continue;
                }
                let mut atom_timing = EngineTiming::default();
                let mut binding = Some(lowered);
                let mut completion = None;
                let mut job = Job::channel(&mut binding, &mut completion, clock.now())
                    .map_err(super::step::port_error)?;
                let result = drive_calibration::<D, _, _>(
                    &mut job,
                    registers,
                    clock,
                    O::OBSERVE_ENGINE_POLLS.then_some(&mut atom_timing),
                )
                .await;
                if O::OBSERVE_ENGINE_POLLS {
                    timing.merge(&atom_timing);
                    observer.channel_action_completed(
                        action,
                        &atom_timing,
                        job.channel_maximum_entries(),
                    );
                }
                result.map_err(super::step::port_error)?;
                let completion = completion.ok_or(PhyTargetPortError::UnexpectedBinding)?;
                match completion {
                    Done::FrequencyReadyTimedOut => {
                        let crate::channel::PhyChipChannelAction::AwaitFrequencyReadyEdge {
                            samples,
                            ..
                        } = child.action()
                        else {
                            return Err(PhyTargetPortError::UnexpectedBinding);
                        };
                        observer.channel_frequency_ready_timed_out(samples);
                    }
                    Done::TxGainCalculated { request, image } => {
                        observer.channel_tx_gain(request, image)
                    }
                    _ => {}
                }
                child
                    .advance(completion)
                    .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
            }
            Err(PhyTargetPortError::RfOperationLimit)
        },
    }
}

#[inline(never)]
fn channel_action_tag(child: &PhyCalibrationChannelTransition) -> u8 {
    crate::tracking::observation::calibration::channel(&child.action())
}

pub(crate) fn complete_channel_direct<
    D: PhyShortDelay,
    P,
    O: PhyTargetObserver,
    C: oer_portable_clock::Clock
        + ?Sized
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
>(
    clock: &C,
    binding: crate::channel::PhyChipChannelExternalBinding,
    platform: &mut P,
    registers: &mut (impl SharedPhyAccess + crate::executor::step::Registers),
    observer: &mut O,
) -> Result<crate::channel::PhyChipChannelCompletion, PhyTargetPortError> {
    use crate::channel::{
        PhyChipChannelAction, PhyChipChannelCompletion, PhyChipChannelExternalBinding,
    };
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
        // The temperature read is run by the engine's caller, which holds
        // the record; it never reaches the engine.
        PhyChipChannelExternalBinding::Temperature => Err(PhyTargetPortError::UnexpectedBinding),
        PhyChipChannelExternalBinding::Timer(binding) => {
            short_settle::<D, _>(clock, binding.micros())?;
            Ok(binding.into_completion())
        }
        PhyChipChannelExternalBinding::I2c(binding) => {
            complete_channel_i2c_direct(clock, binding, registers)
        }
        PhyChipChannelExternalBinding::ForceTxRx(force) => {
            crate::analog::pbus::force_txrx::<D, _>(clock, registers, force);
            Ok(PhyChipChannelCompletion::TxRxForced(force))
        }
        PhyChipChannelExternalBinding::TxGain(binding) => {
            let request = binding.request();
            let completion = binding.execute();
            if let PhyChipChannelCompletion::TxGainCalculated { image, .. } = completion {
                observer.channel_tx_gain(request, image);
            }
            Ok(completion)
        }
    }
}

fn complete_channel_i2c_direct<
    C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
>(
    clock: &C,
    mut binding: crate::channel::PhyChipChannelI2cBinding,
    registers: &mut impl SharedPhyAccess,
) -> Result<crate::channel::PhyChipChannelCompletion, PhyTargetPortError> {
    use crate::calibration::cold::{PhyColdI2cAction, PhyColdI2cError};
    let completed = crate::executor::wait::i2c::complete(
        clock,
        &mut binding,
        crate::channel::PhyChipChannelI2cBinding::action,
        |binding, action| {
            match action {
                PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
                    match binding.start_target(registers) {
                        Ok(()) | Err(PhyColdI2cError::BusyAtStart) => {}
                        Err(_) => return Err(PhyTargetPortError::UnexpectedBinding),
                    }
                }
                PhyColdI2cAction::AwaitReadCompletionEdge { .. }
                | PhyColdI2cAction::AwaitWriteCompletionEdge { .. } => {
                    binding
                        .observe_target_edge(registers)
                        .map_err(|_| PhyTargetPortError::UnexpectedBinding)?;
                }
                PhyColdI2cAction::Complete(_) => {}
            }
            Ok(())
        },
    )?;
    if !completed {
        return Ok(binding.into_timeout_completion());
    }
    binding
        .into_completion()
        .map_err(|_| PhyTargetPortError::UnexpectedBinding)
}
