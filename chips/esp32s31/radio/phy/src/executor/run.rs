//! The port trait and async driver of the registration graph.
//!
//! Only the crate's target ports and validation probes drive this graph;
//! protocol code reaches them through the registered owners.

use core::future::Future;

use crate::calibration::registration::{
    PhyRegisterBindingError, PhyRegisterCompletion, PhyRegisterExternalBinding, PhyRegisterFailure,
    PhyRegisterLocalStep, PhyRegisterOutcome, PhyRegisterTransition, PhyRegisterTransitionError,
};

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

    /// `phy_rf_init`, whole: its procedure over `state`'s record and cold
    /// results. The radio's failure is the inner answer, its site in the
    /// record.
    fn rf_init<'a>(
        &'a mut self,
        state: &'a mut crate::PhyState,
    ) -> impl Future<Output = Result<Result<(), crate::fault::PhyFault>, Self::Error>> + 'a;

    /// The baseband, whole: its program over `state`'s places, tuning to
    /// `channel`; a wait of its hardware that runs out is
    /// written to the state's record. The radio's failure is the inner
    /// answer.
    fn baseband<'a>(
        &'a mut self,
        state: &'a mut crate::PhyState,
        channel: crate::channel::ChannelRequest,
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
            PhyRegisterLocalStep::Rf => {
                let result = port
                    .rf_init(state)
                    .await
                    .map_err(PhyRegisterRunError::Port)?;
                transition
                    .advance_external(state, PhyRegisterCompletion::Rf(result))
                    .map_err(PhyRegisterRunError::Transition)?;
            }
            PhyRegisterLocalStep::Baseband { channel } => {
                let result = port
                    .baseband(state, channel)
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
