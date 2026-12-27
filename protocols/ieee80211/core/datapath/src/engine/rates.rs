//! The rates of one publication: what the peer's controller answers for the width that goes now, as
//! the port sends it on its channel.
//!
//! The controller lies in the peer's link and answers plain rates. They are minted here, in the call
//! of the publication they are for, so no rate that was checked on one channel goes on another.

use oer_protocols_ieee80211_contracts_lower_mac::{
    Channel, Ieee80211Capabilities, OnChannel, RetryPlan, RetryStage, Width,
};
use oer_protocols_ieee80211_core_upper_mac::protection::Widest;
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::channel::ChannelWidth;

use super::Kept;
use crate::plane::{AggregateRates, DataPlan, PlanRates, PpduPlan};

/// How wide a PPDU of the port `K` may go on `channel` where it may be `widest`: at 40 MHz where the
/// port sends so wide. How wide the peer receives is its controller's to know.
pub(super) const fn width_on<K: Ieee80211Capabilities>(channel: Channel, widest: Widest) -> Width {
    match (widest, channel.width()) {
        (Widest::Channel, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below)
            if K::CAPS.rates.ht_widths.includes(Width::Mhz40.set()) =>
        {
            Width::Mhz40
        }
        (Widest::Mhz20 | Widest::Channel, _) => Width::Mhz20,
    }
}

/// The rates of one publication, minted in its call `'c`: asked of the controller that the
/// peer's link keeps.
pub(super) struct Minted<'a, 'c, K>(&'a OnChannel<'c, K>);

impl<'a, 'c, K: Ieee80211Capabilities> Minted<'a, 'c, K> {
    /// On the channel of `on`.
    pub(super) const fn new(on: &'a OnChannel<'c, K>) -> Self {
        Self(on)
    }

    fn width(&self, widest: Widest) -> Width {
        width_on::<K>(self.0.channel(), widest)
    }
}

impl<'c, K: Ieee80211Capabilities, Pace: RateControl, const PEERS: usize>
    PlanRates<'c, K, Kept<Pace>, PEERS> for Minted<'_, 'c, K>
{
    /// Where the channel carries no stage of the controller's plan the slowest rate that both
    /// sides have goes; no plan that was asked with the right width comes to that.
    fn single(
        &mut self,
        kept: &Kept<Pace>,
        _plan: PpduPlan<PEERS>,
        widest: Widest,
    ) -> DataPlan<'c, K> {
        let plan = kept
            .rates
            .alone(self.width(widest))
            .filter_map(|rate| self.0.rate(rate))
            .unwrap_or_else(|| {
                RetryPlan::new(RetryStage {
                    rate: self.0.legacy(kept.slowest).any(),
                    transmissions: core::num::NonZeroU8::MIN,
                })
            });
        DataPlan::Peer(plan)
    }

    fn aggregate(
        &mut self,
        kept: &Kept<Pace>,
        _plan: PpduPlan<PEERS>,
        widest: Widest,
    ) -> Option<AggregateRates<'c, K>> {
        let rate = self.0.rate(kept.rates.aggregate(self.width(widest)))?;
        let rate = self.0.ampdu_rate(rate)?;
        Some(AggregateRates { rate })
    }
}
