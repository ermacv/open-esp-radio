//! What drives the regulators of the harts' domain, as the boot reports it. The start of the
//! loop is each chip's driver's (on the S31,
//! `oer-soc-espressif-esp32s31-drivers-automatic-voltage`).

/// What drives the harts' and the LP system's regulators.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoreVoltage {
    /// The code computed for every chip: this one carries no calibration for the loop.
    Fixed,
    /// The voltage monitor's loop.
    Automatic(LoopStarted),
}

/// What the loop had when its start ended. It moves on from there: its codes come to rest
/// later, behind the boot's line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoopStarted {
    /// The code of the harts' regulator.
    pub harts: u8,
    /// The code of the LP system's regulator.
    pub lp_system: u8,
    /// The delay cells that the monitor counted.
    pub count: u8,
}
