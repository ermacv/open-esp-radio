//! The rates of one publication: what the peer's controller answers for the width that goes now, as
//! the port sends it on its channel.
//!
//! The controller lies in the peer's link and answers plain rates. They are minted here, in the call
//! of the publication they are for, so no rate that was checked on one channel goes on another.

use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduRate, Channel, Ieee80211Capabilities, OnChannel, PortRate, Protection, RetryPlan,
    RetryStage, Width,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

use crate::plane::{AggregateRates, PlanRates, PpduPlan};

/// How wide a PPDU may go on `channel`: as wide as it is. How wide the peer receives is its
/// controller's to know.
pub(super) const fn width_on(channel: Channel) -> Width {
    match channel.width() {
        ChannelWidth::Mhz20 => Width::Mhz20,
        ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below => Width::Mhz40,
    }
}

/// Both answers of one peer's controller, minted in the call `'c` of its publication.
pub(super) struct Minted<'c, K> {
    single: RetryPlan<PortRate<'c, K>>,
    aggregate: Option<AmpduRate<'c, K>>,
}

impl<'c, K: Ieee80211Capabilities> Minted<'c, K> {
    /// What `control` answers for `width`, on the channel of `on`. Where the channel carries no stage of its plan the
    /// `slowest` rate that both sides have goes; no plan that was asked with the right width comes to
    /// that.
    pub(super) fn of(
        on: &OnChannel<'c, K>,
        width: Width,
        control: &impl RateControl,
        slowest: LegacyRate,
    ) -> Self {
        let single = control
            .alone(width)
            .filter_map(|rate| on.rate(rate))
            .unwrap_or_else(|| {
                RetryPlan::new(RetryStage {
                    rate: on.legacy(slowest),
                    transmissions: core::num::NonZeroU8::MIN,
                    protection: Protection::None,
                })
            });
        Self {
            single,
            aggregate: on
                .rate(control.aggregate(width))
                .and_then(|rate| on.ampdu_rate(rate)),
        }
    }
}

impl<'c, K, const PEERS: usize> PlanRates<'c, K, PEERS> for Minted<'c, K> {
    fn single(&mut self, _plan: PpduPlan<PEERS>) -> RetryPlan<PortRate<'c, K>> {
        self.single
    }

    fn aggregate(&mut self, _plan: PpduPlan<PEERS>) -> Option<AggregateRates<'c, K>> {
        self.aggregate.map(|rate| AggregateRates { rate })
    }
}
