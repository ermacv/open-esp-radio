//! Port traits and async drivers for the registration and tracking graphs.
//!
//! Only the crate's target ports and validation probes drive these graphs;
//! protocol code reaches them through the registered owners.

use core::future::Future;

use crate::calibration::registration::{
    PhyRegisterBindingError, PhyRegisterCompletion, PhyRegisterExternalBinding, PhyRegisterFailure,
    PhyRegisterLocalStep, PhyRegisterOutcome, PhyRegisterTransition, PhyRegisterTransitionError,
};

const PARAM_TRACKING_PARENT_EDGE_LIMIT: u8 = 16;

/// Async completion boundary for one identity-bound PHY hardware operation.
///
/// Implementations must consume the binding exactly once. MMIO-only bindings
/// may return `Ready` after their finite register sequence. Settling and
/// readiness execution follows the target timing contract: bounded direct
/// observations and short synchronous settles may complete in the current
/// poll; longer waits use a Rust-owned timer or interrupt. No implementation
/// may use an unbounded polling loop, allocate, or invoke a vendor/ROM radio
/// parent. Hardware ownership remains retained across either wait mechanism.
///
/// The returned future is an associated, statically dispatched type. No
/// `Box`, trait object, or allocator is required by this interface.
pub trait PhyRegisterPort {
    type Error;

    /// The baseband, whole: its program over `state`'s places, tuning to
    /// `channel_or_frequency`; a wait of its hardware that runs out is
    /// written to the state's record. The radio's failure is the inner
    /// answer.
    fn baseband<'a>(
        &'a mut self,
        state: &'a mut crate::PhyState,
        channel_or_frequency: u16,
    ) -> impl Future<
        Output = Result<Result<(), crate::calibration::baseband::PhyBbInitFailure>, Self::Error>,
    > + 'a;

    /// One external edge; a wait of its hardware that runs out is written
    /// to `record`.
    fn complete<'a>(
        &'a mut self,
        binding: PhyRegisterExternalBinding,
        record: &'a mut crate::record::PhyRecord,
    ) -> impl Future<Output = Result<PhyRegisterCompletion, Self::Error>> + 'a;
}

/// Async completion boundary for one complete outer periodic-tracking child.
pub trait PhyParamTrackingPort {
    type Error;

    fn complete<'port>(
        &'port mut self,
        pending: &'port mut crate::tracking::parameters::PhyParamTrackingTransition,
        state: &'port mut crate::PhyState,
    ) -> impl Future<
        Output = Result<crate::tracking::parameters::PhyParamTrackingCompletion, Self::Error>,
    > + 'port;
}

/// Failure reported while driving a caller-owned registration transition.
///
/// This generic executor is also the host-model boundary: safe test ports may
/// synthesize completions without touching hardware. Consequently, completing
/// this runner never creates target-registration authority. A completed model
/// transition can recover only ordinary state through
/// `PhyRegisterTransition::into_model_parts`.
///
/// The transition is borrowed rather than consumed. After any error, the
/// caller still owns it and can inspect its state. After a terminal radio
/// failure, `PhyRegisterTransition::into_failed_parts` recovers the ordinary
/// PHY owner and retry input. On ESP32-S31 targets, only the concrete opaque
/// target-attempt runner can yield [`crate::RegisteredPhyState`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRegisterRunError<E> {
    /// The stage of the action that could not be lowered identifies the
    /// missing hardware binding without requiring an instrumented build.
    Lowering {
        stage: crate::calibration::registration::PhyRegisterStage,
        error: PhyRegisterBindingError,
    },
    Port(E),
    Transition(PhyRegisterTransitionError),
    Radio(PhyRegisterFailure),
}

/// Failure while driving one complete `phy_param_track_tot` request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyParamTrackingRunError<E> {
    Port(E),
    Transition(crate::tracking::parameters::PhyParamTrackingTransitionError),
    ParentEdgeLimit,
}

/// Drive `register_chipv7_phy` as a Rust async state machine or host model.
///
/// Local arithmetic and ownership transitions run synchronously because they
/// cannot wait on hardware. Every external edge is first lowered to an
/// exhaustive source-owned binding and then awaited through `port`.
///
/// `port` is a caller-provided completion oracle. This function deliberately
/// returns only a value outcome and cannot mint hardware-registration proof.
pub async fn run_phy_register<P: PhyRegisterPort>(
    transition: &mut PhyRegisterTransition,
    state: &mut crate::PhyState,
    port: &mut P,
) -> Result<PhyRegisterOutcome, PhyRegisterRunError<P::Error>> {
    loop {
        match transition
            .step_local(state)
            .map_err(PhyRegisterRunError::Transition)?
        {
            PhyRegisterLocalStep::StateAdvanced => {}
            PhyRegisterLocalStep::Baseband {
                channel_or_frequency,
            } => {
                let result = port
                    .baseband(state, channel_or_frequency)
                    .await
                    .map_err(PhyRegisterRunError::Port)?;
                transition
                    .advance_external(state, PhyRegisterCompletion::Baseband(result))
                    .map_err(PhyRegisterRunError::Transition)?;
            }
            PhyRegisterLocalStep::External(action) => {
                let binding = PhyRegisterExternalBinding::lower(action).map_err(|error| {
                    PhyRegisterRunError::Lowering {
                        stage: action.stage(),
                        error,
                    }
                })?;
                let completion = port
                    .complete(binding, state.record_mut())
                    .await
                    .map_err(PhyRegisterRunError::Port)?;
                transition
                    .advance_external(state, completion)
                    .map_err(PhyRegisterRunError::Transition)?;
            }
            PhyRegisterLocalStep::Complete(outcome) => return Ok(outcome),
            PhyRegisterLocalStep::Failed(failure) => {
                return Err(PhyRegisterRunError::Radio(failure));
            }
        }
    }
}

/// Drive every selected child of one unique pending PHY-client request.
///
/// `EnterCritical`/`ExitCritical` are ownership boundaries rather than CPU
/// interrupt masking: the affine [`crate::tracking::parameters::PhyParamTrackingTransition`]
/// owner excludes a concurrent radio transition while asynchronous hardware
/// timers and interrupts remain able to make progress.
///
/// On error, callers must consume `pending` through its fail-stop path. A
/// terminal success leaves it ready for `into_owner`.
pub async fn run_phy_param_tracking<P: PhyParamTrackingPort>(
    pending: &mut crate::tracking::parameters::PhyParamTrackingTransition,
    state: &mut crate::PhyState,
    port: &mut P,
) -> Result<crate::tracking::parameters::PhyParamTrackingOutcome, PhyParamTrackingRunError<P::Error>>
{
    for _ in 0..PARAM_TRACKING_PARENT_EDGE_LIMIT {
        match pending.action() {
            crate::tracking::parameters::PhyParamTrackingAction::Complete(outcome) => {
                return Ok(outcome);
            }
            _ => {
                let completion = port
                    .complete(pending, state)
                    .await
                    .map_err(PhyParamTrackingRunError::Port)?;
                pending
                    .advance(completion)
                    .map_err(PhyParamTrackingRunError::Transition)?;
            }
        }
    }
    Err(PhyParamTrackingRunError::ParentEdgeLimit)
}
