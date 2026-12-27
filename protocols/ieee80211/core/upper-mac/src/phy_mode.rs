//! The PHY of one association, its format and its channel width, and the
//! elements its request carries.
use oer_protocols_ieee80211_contracts_lower_mac::{HeAssociation, PhyFormat, Width};
use oer_protocols_ieee80211_wire::he::{HeCapabilities, HePeerState};
use oer_protocols_ieee80211_wire::ht::HtPeerCapabilities;
use oer_protocols_ieee80211_wire::station::{
    AssociationCapabilities, AssociationPhyElements, HeUlMuPowerCapability, StaPowerCapability,
};

/// The PHY of one association: a format and a channel width it has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyMode {
    format: PhyFormat,
    width: Width,
}

impl PhyMode {
    /// Non-HT, at 20 MHz.
    pub const NON_HT: Self = Self {
        format: PhyFormat::NonHt,
        width: Width::Mhz20,
    };
    /// HE, at 20 MHz.
    pub const HE: Self = Self {
        format: PhyFormat::He,
        width: Width::Mhz20,
    };

    /// HT at `width`.
    pub const fn ht(width: Width) -> Self {
        Self {
            format: PhyFormat::Ht,
            width,
        }
    }

    /// The format.
    pub const fn format(self) -> PhyFormat {
        self.format
    }

    /// The width.
    pub const fn width(self) -> Width {
        self.width
    }

    /// The HT Capabilities element of a station in this mode, none of a non-HT one.
    pub const fn ht_capability(self, capabilities: &AssociationCapabilities) -> Option<&[u8; 28]> {
        match (self.format, self.width) {
            (PhyFormat::NonHt, _) => None,
            (PhyFormat::Ht, Width::Mhz20) => Some(&capabilities.ht.mhz20),
            (PhyFormat::Ht, Width::Mhz40) => Some(&capabilities.ht.mhz40),
            (PhyFormat::He, _) => Some(&capabilities.ht_with_he),
        }
    }
}

/// What a linked peer receives, by the format of the link: each has what the one
/// before it has, and more.
///
/// An HE peer is an HT one too. SOURCE: IEEE Std 802.11-2024, 4.3.16, for the
/// 2.4 GHz band.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerFormat {
    /// Non-HT, at 20 MHz.
    NonHt,
    /// HT at `width`.
    Ht {
        width: Width,
        ht: HtPeerCapabilities,
    },
    /// HE at 20 MHz.
    He { ht: HtPeerCapabilities, he: HePeer },
}

/// What an HE peer has besides HT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HePeer {
    pub capabilities: HeCapabilities,
    /// What its HE elements say of the link, the BSS color among it.
    pub state: HePeerState,
    /// What the station's MAC follows of the association: `state`, the AID and
    /// the peer's Minimum MPDU Start Spacing.
    pub association: HeAssociation,
}

impl PeerFormat {
    /// The link's format and width.
    pub const fn mode(&self) -> PhyMode {
        match self {
            Self::NonHt => PhyMode::NON_HT,
            Self::Ht { width, .. } => PhyMode::ht(*width),
            Self::He { .. } => PhyMode::HE,
        }
    }

    /// Its HT capabilities; none of a non-HT peer.
    pub const fn ht(&self) -> Option<&HtPeerCapabilities> {
        match self {
            Self::NonHt => None,
            Self::Ht { ht, .. } | Self::He { ht, .. } => Some(ht),
        }
    }

    /// What it has of HE; none of another peer.
    pub const fn he(&self) -> Option<&HePeer> {
        match self {
            Self::NonHt | Self::Ht { .. } => None,
            Self::He { he, .. } => Some(he),
        }
    }
}

/// The PHY a join decided with its access point, before its request, and the
/// access point's HT capabilities where it has them: what
/// the request carries follows from it, an HE one with its power elements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NegotiatedPhy {
    /// Non-HT, at 20 MHz.
    NonHt,
    /// HT at `width`.
    Ht {
        width: Width,
        peer: HtPeerCapabilities,
    },
    /// HE at 20 MHz, with the HE Power Capability and the HE UL-MU power
    /// capability its request carries.
    He {
        peer: HtPeerCapabilities,
        power_capability: StaPowerCapability,
        he_ul_mu_power: HeUlMuPowerCapability,
    },
}

impl NegotiatedPhy {
    /// The association's format and width.
    pub const fn mode(self) -> PhyMode {
        match self {
            Self::NonHt => PhyMode::NON_HT,
            Self::Ht { width, .. } => PhyMode::ht(width),
            Self::He { .. } => PhyMode::HE,
        }
    }

    /// The elements the request carries: an HT request the HT element of its
    /// width; an HE one the HT element beside HE, its HE element and its
    /// power elements.
    pub const fn elements(
        self,
        capabilities: &AssociationCapabilities,
    ) -> AssociationPhyElements<'_> {
        match self {
            Self::NonHt => AssociationPhyElements::NonHt,
            Self::Ht { width, .. } => AssociationPhyElements::Ht {
                ht_capability: match width {
                    Width::Mhz20 => &capabilities.ht.mhz20,
                    Width::Mhz40 => &capabilities.ht.mhz40,
                },
            },
            Self::He {
                power_capability,
                he_ul_mu_power,
                ..
            } => AssociationPhyElements::He {
                ht_capability: &capabilities.ht_with_he,
                he_capability: &capabilities.he,
                power_capability,
                he_ul_mu_power,
            },
        }
    }
}

#[cfg(test)]
mod tests;
