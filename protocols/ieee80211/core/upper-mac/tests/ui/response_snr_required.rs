#![no_std]
//! A port whose evidence does not say whether it measured the response's SNR teaches
//! no controller.
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AckSnr, AggregateOutcome, BlockAckSnr, SingleOutcome, Snr, SnrSample,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{BlockAckTally, RateControl};

/// Evidence that splits into an SNR sample or none.
pub struct Measured(Snr);

impl AckSnr for Measured {
    fn snr_sample(&self) -> SnrSample {
        SnrSample::Measured(self.0)
    }
}

impl BlockAckSnr for Measured {
    fn snr_sample(&self) -> SnrSample {
        SnrSample::Measured(self.0)
    }
}

/// Evidence of a backend that does not say whether it measured.
pub struct Opaque;

#[cfg(not(ui_reject))]
type Evidence = Measured;
#[cfg(ui_reject)]
type Evidence = Opaque;

pub fn alone<C: RateControl>(
    control: &mut C,
    now: Instant,
    outcome: &SingleOutcome<Evidence, ()>,
) {
    control.alone_settled(now, outcome); // ui-error: E0277
}

pub fn aggregate<C: RateControl>(
    control: &mut C,
    now: Instant,
    tally: BlockAckTally,
    outcome: &AggregateOutcome<Evidence, ()>,
) {
    control.aggregate_settled(now, tally, outcome); // ui-error: E0277
}
