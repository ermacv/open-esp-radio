//! Diagnostic-only copies of existing estimator completions. The RF owner is unchanged.
use crate::calibration::estimator::PhyDcIqEstimateOutcome;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context {
    pub gain: u8,
    pub measurement: u8,
    pub shared_radio: bool,
    pub radio_stage: bool,
    pub fine_code: Option<u8>,
    pub high_level: bool,
    pub frequency_code: Option<u16>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Correction {
    pub context: Context,
    pub configuration: [u16; 2],
    pub iterations: u8,
    pub converged: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub context: Context,
    pub iteration: u8,
    pub chain: u8,
    pub control: u16,
    pub mode: u8,
}
/// One DC/IQ estimate of the RX gain's calibration: its request in its
/// search's context and what it measured. A time an observer wants it reads
/// from its own clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DcIq {
    pub request: Request,
    /// The estimate's I, Q and power.
    pub estimate: [i32; 3],
    pub readiness_activity_edges: u16,
}
impl DcIq {
    pub(crate) const fn observed(context: Context, outcome: &PhyDcIqEstimateOutcome) -> Self {
        Self {
            request: Request {
                context,
                iteration: outcome.request.iteration,
                chain: outcome.request.chain,
                control: outcome.request.control,
                mode: outcome.request.mode,
            },
            estimate: [
                outcome.estimate.i,
                outcome.estimate.q,
                outcome.estimate.power,
            ],
            readiness_activity_edges: outcome.readiness_activity_edges,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SarPhase {
    DetectorConfigured,
    ToneConfigured,
    ReferenceControl,
    ToneArmed,
    Triggered,
    Ready,
    TimedOut,
    Captured,
    ToneCleared,
    ToneStopped,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pwdet {
    pub started_micros: u64,
    pub finished_micros: u64,
    pub phase: SarPhase,
    pub measurement: Option<u8>,
    pub sample: Option<u8>,
    pub value: Option<u16>,
}
impl Pwdet {
    #[cfg(test)]
    pub(crate) fn observed(
        started_micros: u64,
        finished_micros: u64,
        c: crate::tx::power_detector::PhyPwdetCompletion,
    ) -> Option<Self> {
        use crate::tx::power_detector::PhyPwdetCompletion as C;
        let (phase, measurement, sample, value) = match c {
            C::PowerDetectorConfigured => (SarPhase::DetectorConfigured, None, None, None),
            C::ToneConfigured => (SarPhase::ToneConfigured, None, None, None),
            C::ReferenceControlWritten { value } => {
                (SarPhase::ReferenceControl, None, None, Some(value))
            }
            C::ToneArmed {
                measurement_index,
                sample_index,
            } => (
                SarPhase::ToneArmed,
                Some(measurement_index),
                Some(sample_index),
                None,
            ),
            C::SarTriggered {
                measurement_index,
                sample_index,
            } => (
                SarPhase::Triggered,
                Some(measurement_index),
                Some(sample_index),
                None,
            ),
            C::SarReadyObserved {
                measurement_index,
                sample_index,
                not_ready_samples,
            } => (
                SarPhase::Ready,
                Some(measurement_index),
                Some(sample_index),
                Some(not_ready_samples),
            ),
            C::SarReadyDeadlineElapsed {
                measurement_index,
                sample_index,
            } => (
                SarPhase::TimedOut,
                Some(measurement_index),
                Some(sample_index),
                None,
            ),
            C::SarSampled {
                measurement_index,
                sample_index,
                value,
            } => (
                SarPhase::Captured,
                Some(measurement_index),
                Some(sample_index),
                Some(value),
            ),
            C::ToneArmCleared {
                measurement_index,
                sample_index,
            } => (
                SarPhase::ToneCleared,
                Some(measurement_index),
                Some(sample_index),
                None,
            ),
            C::ToneStopped => (SarPhase::ToneStopped, None, None, None),
            _ => return None,
        };
        Some(Self {
            started_micros,
            finished_micros,
            phase,
            measurement,
            sample,
            value,
        })
    }
}
