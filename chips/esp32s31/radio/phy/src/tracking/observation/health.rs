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
