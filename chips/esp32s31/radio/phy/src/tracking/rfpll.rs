//! The RFPLL capacitor's thermal gate: when a tracking pass corrects the
//! capacitor. The correction itself is `target_port::tracking::rfpll`, its
//! search `analog::rfpll::track_cap`, its memory update
//! `analog::frequency::cap_memory`.
//!
//! Reference: `phy_rfpll_cap_track_new` of the pinned esp-phy-lib `libphy.a`
//! (`chips/esp32s31/vendor/artifacts.toml`). See the
//! [module contract](rfpll/README.md).

/// What decides a correction: the temperature, the RFPLL's reference, the
/// channel the frequency memory is restored to, and the debug policy's
/// threshold, if it sets one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub current_temperature: i16,
    pub reference_temperature: i16,
    pub current: crate::analog::rfpll::TableFrequency,
    pub threshold_override: Option<u8>,
}

impl Request {
    /// Threshold in PHY sensor units, without a Celsius conversion claim.
    /// An explicit zero admits work even when temperature is unchanged.
    pub const fn threshold(self) -> u8 {
        match self.threshold_override {
            Some(value) => value,
            None => 15,
        }
    }

    /// Whether the temperature has moved from the reference by the threshold
    /// or more, warming or cooling.
    pub const fn is_due(self) -> bool {
        self.current_temperature
            .abs_diff(self.reference_temperature)
            >= self.threshold() as u16
    }
}

#[cfg(test)]
mod tests;
