//! A tracking pass in three steps: the PHY measures, the application's
//! policy decides, the pass executes what it was told.
//!
//! The measurement is [`crate::measure_temperature`]'s [`Measured`]; what
//! a decision needs is [`crate::PhyState::tracking_inputs`]'s
//! [`TrackingInputs`]; the policy answers a [`TrackingDecision`], which
//! [`Measured::decide`] joins to the measurement it was made on. The pass
//! takes the [`Decided`]: a decision on a value kept from before cannot be
//! made, because a measurement is used once.

use oer_portable_time_values::Duration;

use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    Temperature, TemperatureShift,
};

/// What a branch of the pass does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Branch {
    /// It runs.
    Run,
    /// It does not run; what it keeps stays as it is.
    Keep,
}

/// What the common branch does about a channel that is busy where it calibrates: at 2 484 MHz, whatever
/// channel the radio is on. The application's value, given before the pass.
///
/// A source that goes on makes the gain's calibration three to four times as long, up to 26 ms, in which the
/// radio neither sends nor receives (SOURCE: HW_S31_BUSY_BEFORE_THE_GAIN_20261229). When a branch that kept its
/// codes is asked for again is the policy's: its shift stays, so the next pass finds it due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Busy {
    /// Calibrate whatever is heard: the vendor's, which does not listen, and so nor does this.
    GoOn,
    /// Listen for one estimate before the search, 58 us, and keep the codes where a source is heard.
    ///
    /// It bounds no pass: a source that sends in bursts may be silent for that estimate, and the calibration then runs
    /// under it (the same source). Whoever needs a bound has none here.
    Keep,
}

/// What the calibration's common branch does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Common {
    /// It runs, and does so about a busy channel.
    Run(Busy),
    /// It does not run; what it keeps stays as it is.
    Keep,
}

/// The policy's answer: what each branch of the pass does. The Wi-Fi
/// PHY-I2C band is not among them: it is a table of the temperature,
/// written when the band changes, on every pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackingDecision {
    /// The RFPLL capacitance's correction (`phy_rfpll_cap_track_new`).
    pub rfpll: Branch,
    /// The TX power's gain base recomputed from the measurement
    /// (`phy_txpwr_cal_track_new`'s recomputation; it is published when it
    /// differs).
    pub tx_power: Branch,
    /// The calibration's common branch (`phy_cal_param_track`'s first).
    pub common: Common,
    /// The calibration's transmit branch (its second).
    pub transmit: Branch,
}

/// The calibration's part of a decision: its two branches and the
/// temperature they were decided at, which each commits as its reference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CalibrationBranches {
    pub common: Common,
    pub transmit: Branch,
    pub decided_at: Temperature,
}

/// What a decision is made from: the measured temperature, each branch's
/// shift from the temperature it last ran at, and the time since the last
/// pass. Changes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackingInputs {
    pub temperature: Temperature,
    /// From the RFPLL's reference.
    pub rfpll: TemperatureShift,
    /// From the temperature the TX power's gain base was last computed at.
    pub tx_power: TemperatureShift,
    /// From the common branch's reference.
    pub common: TemperatureShift,
    /// From the transmit branch's reference.
    pub transmit: TemperatureShift,
    /// Since the last pass ended; none before the first.
    pub since: Option<Duration>,
}

/// A measurement of the temperature for one pass: made by
/// [`crate::measure_temperature`] alone, used once by [`Self::decide`].
/// Two bytes.
#[derive(Debug, Eq, PartialEq)]
pub struct Measured {
    temperature: Temperature,
}

impl Measured {
    pub(crate) const fn new(temperature: Temperature) -> Self {
        Self { temperature }
    }

    /// The measured temperature.
    pub const fn temperature(&self) -> Temperature {
        self.temperature
    }

    /// The decision made on this measurement, joined to it for one pass.
    pub const fn decide(self, decision: TrackingDecision) -> Decided {
        Decided {
            temperature: self.temperature,
            decision,
        }
    }
}

/// A decision with the measurement it was made on, for one pass.
#[derive(Debug, Eq, PartialEq)]
pub struct Decided {
    temperature: Temperature,
    decision: TrackingDecision,
}

impl Decided {
    /// The measurement the decision was made on.
    pub const fn temperature(&self) -> Temperature {
        self.temperature
    }

    /// The decision.
    pub const fn decision(&self) -> TrackingDecision {
        self.decision
    }

    /// The calibration's part of it, at the measurement it was made on.
    pub const fn calibration(&self) -> CalibrationBranches {
        CalibrationBranches {
            common: self.decision.common,
            transmit: self.decision.transmit,
            decided_at: self.temperature,
        }
    }
}

#[cfg(test)]
mod tests;
