//! What the arbiter reads of a MAC service, and a monitor's receive metadata.

use crate::{Aggregation, RxCryptoStatus, RxEvidence};
use oer_protocols_ieee80211_wire::{channel::Channel, phy::PhyRate};

/// The monitor taps the complete driver implements today. The interfaces a
/// port serves are its layouts' types, not a value here.
///
/// This advertises source-owned service, not latent hardware ability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacInterfaceCapabilities {
    /// A monitor tap can own the radio without a protocol VIF.
    pub standalone_monitor: crate::Support,
    /// A monitor tap can remain active while a protocol VIF runs.
    pub monitor_with_interfaces: crate::Support,
    pub raw_monitor_tap: crate::Support,
    pub normalized_monitor_tap: crate::Support,
    pub protocol_validated_monitor_tap: crate::Support,
}

impl MacInterfaceCapabilities {
    pub const fn supports_monitor_tap(self, point: crate::MonitorTapPoint) -> bool {
        match point {
            crate::MonitorTapPoint::Raw => self.raw_monitor_tap.is_supported(),
            crate::MonitorTapPoint::Normalized => self.normalized_monitor_tap.is_supported(),
            crate::MonitorTapPoint::ProtocolValidated => {
                self.protocol_validated_monitor_tap.is_supported()
            }
        }
    }
}

/// Complete portable description of one MAC service implementation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacServiceCapabilities {
    pub interfaces: MacInterfaceCapabilities,
    /// Simultaneously active radio channel contexts.
    pub channel_contexts: u8,
}

/// Portable metadata carried with one received MPDU.
///
/// `Rate` is the portable [`PhyRate`] unless a backend keeps its own typed
/// PHY record for chip-side consumers, following the same rule as
/// [`MacTxStatus`]; [`Self::map_rate`] converts it. A backend may publish the
/// physical fields immediately and leave semantic fields unavailable until
/// protocol validation has run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacRxMetadata<Rate = PhyRate> {
    /// The channel the frame was received on, when a backend observed it;
    /// a backend's configured channel is not per-frame evidence.
    pub channel: RxEvidence<Channel>,
    pub rate: RxEvidence<Rate>,
    pub rssi_dbm: RxEvidence<oer_protocols_ieee80211_wire::power::Dbm>,
    pub crypto: RxEvidence<RxCryptoStatus>,
    /// How this MPDU was carried in its PPDU, with its provenance.
    pub aggregation: RxEvidence<Aggregation>,
    /// Whether this MPDU carries an A-MSDU payload.
    ///
    /// A-MPDU and A-MSDU are independent, each with its own evidence: the
    /// QoS Control field's A-MSDU Present subfield (IEEE Std 802.11-2020,
    /// 9.2.4.5) can be proved by protocol parsing without the aggregation.
    pub amsdu: RxEvidence<bool>,
}

impl<Rate> MacRxMetadata<Rate> {
    /// Metadata for a synthetic event or a boundary that has not observed any
    /// receive status. This is not a successful/zero-valued hardware sample.
    pub const fn unavailable() -> Self {
        Self {
            channel: RxEvidence::Unavailable,
            rate: RxEvidence::Unavailable,
            rssi_dbm: RxEvidence::Unavailable,
            crypto: RxEvidence::Unavailable,
            aggregation: RxEvidence::Unavailable,
            amsdu: RxEvidence::Unavailable,
        }
    }

    /// The same metadata with its rate converted, keeping the rate's
    /// provenance; a rate `convert` finds no value in becomes unavailable.
    /// A backend's chip-typed rate becomes the portable [`PhyRate`] this way.
    pub fn map_rate<U>(self, convert: impl FnOnce(Rate) -> Option<U>) -> MacRxMetadata<U> {
        MacRxMetadata {
            channel: self.channel,
            rate: self.rate.and_then(convert),
            rssi_dbm: self.rssi_dbm,
            crypto: self.crypto,
            aggregation: self.aggregation,
            amsdu: self.amsdu,
        }
    }
}

#[cfg(test)]
mod tests;
