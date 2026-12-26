//! The rates of one publication: what the peer's controller answers for the width that goes now, as
//! the port sends it on its channel.
//!
//! The controller lies in the peer's link and answers plain rates. The port mints them here, before
//! each publication, so that no rate that was checked on one channel goes on another.

use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduRate, PhyRate, PortRate, PortRates, Protection, RetryPlan, RetryStage, Width,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

use crate::plane::{AggregateRates, PlanRates, PpduPlan};

/// How wide a PPDU may go now: as the port's channel is. How wide the peer receives is its
/// controller's to know.
pub(super) fn width_now<'id>(port: &impl PortRates<'id>) -> Width {
    match port.channel().width() {
        ChannelWidth::Mhz20 => Width::Mhz20,
        ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below => Width::Mhz40,
    }
}

/// Both answers of one peer's controller, which the port sends.
pub(super) struct Minted<'id, K> {
    single: RetryPlan<PortRate<'id, K>>,
    aggregate: Option<AmpduRate<'id, K>>,
}

impl<'id, K> Minted<'id, K> {
    /// What `control` answers now, over `port`. Where the channel carries no stage of its plan the
    /// `slowest` rate that both sides have goes; no plan that was asked with the right width comes to
    /// that. `None` when the channel does not carry that one either, which an association on it
    /// excludes.
    pub(super) fn of<P: PortRates<'id, Caps = K>>(
        port: &P,
        control: &impl RateControl,
        slowest: LegacyRate,
    ) -> Option<Self> {
        let width = width_now(port);
        let single = control
            .alone(width)
            .filter_map(|rate| port.rate(rate))
            .or_else(|| {
                Some(RetryPlan::new(RetryStage {
                    rate: port.rate(PhyRate::Legacy(slowest))?,
                    transmissions: core::num::NonZeroU8::MIN,
                    protection: Protection::None,
                }))
            })?;
        Some(Self {
            single,
            aggregate: port
                .rate(control.aggregate(width))
                .and_then(|rate| port.ampdu_rate(rate)),
        })
    }
}

impl<'id, K, const PEERS: usize> PlanRates<'id, K, PEERS> for Minted<'id, K> {
    fn single(&mut self, _plan: PpduPlan<PEERS>) -> RetryPlan<PortRate<'id, K>> {
        self.single
    }

    fn aggregate(&mut self, _plan: PpduPlan<PEERS>) -> Option<AggregateRates<'id, K>> {
        self.aggregate.map(|rate| AggregateRates { rate })
    }
}
