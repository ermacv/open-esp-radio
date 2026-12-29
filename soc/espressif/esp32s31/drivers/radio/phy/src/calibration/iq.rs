//! What a calibration of the I and Q paths moves a correction by. The correction itself is the front
//! end's ([`oer_ip_espressif_fe_block::iq_correction::IqCorrection`]).

/// What a measurement of the mismatch moves a correction by, before any bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IqStep {
    pub gain: i8,
    pub phase: i8,
}
