//! The application's numbers: when to track, at which shifts of the temperature
//! a branch of a pass runs, and when RF closes.

use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_drivers_radio_phy::owner::TRACKING_PERIOD;
use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::{
    Branch, Busy, Common, TrackingDecision, TrackingInputs,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;

/// The application's policy of the radio, a constant of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfPolicy {
    /// The time from one tracking pass to the next, while a run lasts.
    pub tracking_period: Duration,
    /// The shifts at which a pass's branches run.
    thresholds: Thresholds,
    /// What a pass does about a channel that is busy where the receiver's gain is calibrated. A pass that kept the
    /// codes is made again a [`Self::tracking_period`] later. Its limit lies above the calibration's threshold.
    busy: OnBusy,
    /// How long RF stays open with nobody needing it.
    pub rf_idle: Duration,
}

impl RfPolicy {
    /// The vendor's period and thresholds, and RF open for `rf_idle` after the
    /// last run. The vendor closes RF at its last user's end.
    pub const fn vendor(rf_idle: Duration) -> Self {
        Self {
            tracking_period: TRACKING_PERIOD,
            thresholds: Thresholds::VENDOR,
            busy: OnBusy::GoOn,
            rf_idle,
        }
    }

    /// This policy with other `thresholds`, and `busy` about a busy channel; none where the limit of what is kept
    /// is not above the calibration's threshold, for then no pass would keep anything.
    #[must_use]
    pub const fn with(self, thresholds: Thresholds, busy: OnBusy) -> Option<Self> {
        match busy {
            OnBusy::KeepBelow(limit) if !limit.exceeds(thresholds.calibration) => None,
            OnBusy::GoOn | OnBusy::KeepBelow(_) => Some(Self {
                thresholds,
                busy,
                ..self
            }),
        }
    }

    /// The decision on `inputs`.
    pub fn decide(&self, inputs: &TrackingInputs) -> TrackingDecision {
        let at = |shift: TemperatureShift, threshold: TemperatureShift| {
            if shift >= threshold {
                Branch::Run
            } else {
                Branch::Keep
            }
        };
        let Thresholds {
            rfpll,
            tx_power,
            calibration,
        } = self.thresholds;
        TrackingDecision {
            rfpll: at(inputs.rfpll, rfpll),
            tx_power: at(inputs.tx_power, tx_power),
            common: match at(inputs.common, calibration) {
                Branch::Run => Common::Run(self.busy.at(inputs.common)),
                Branch::Keep => Common::Keep,
            },
            transmit: at(inputs.transmit, calibration),
        }
    }
}

/// What a pass does about a channel that is busy where the receiver's gain is calibrated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OnBusy {
    /// Calibrate whatever is heard: the vendor's.
    GoOn,
    /// Keep the codes while the temperature has shifted by less than this since they were found, and calibrate
    /// whatever is heard from there on: a source that never ends does not leave them for good.
    KeepBelow(TemperatureShift),
}

impl OnBusy {
    /// What the PHY is told at `shift`.
    fn at(self, shift: TemperatureShift) -> Busy {
        match self {
            Self::KeepBelow(limit) if shift < limit => Busy::Keep,
            Self::KeepBelow(_) | Self::GoOn => Busy::GoOn,
        }
    }
}

/// The shifts of the temperature, from a branch's own reference, from which the
/// branch runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Thresholds {
    /// The RFPLL's.
    pub rfpll: TemperatureShift,
    /// The transmit power's, on the bounded temperature.
    pub tx_power: TemperatureShift,
    /// The calibration's, for its common and its transmit branch.
    pub calibration: TemperatureShift,
}

impl Thresholds {
    /// The vendor's.
    pub const VENDOR: Self = Self {
        // SOURCE: libphy `phy_rfpll_cap_track_new`'s default, 15 degrees.
        rfpll: TemperatureShift::from_degrees(15),
        // SOURCE: libphy `phy_txpwr_cal_track_new`'s relaxed threshold,
        // selected by `phy_param[0x1ab]` = 1 of the initial data
        // (BLOB_LIBPHY_PHY_PARAM_READERS_20261213).
        tx_power: TemperatureShift::from_degrees(10),
        // SOURCE: libphy `phy_cal_param_track`'s default, 30 degrees.
        calibration: TemperatureShift::from_degrees(30),
    };
}
