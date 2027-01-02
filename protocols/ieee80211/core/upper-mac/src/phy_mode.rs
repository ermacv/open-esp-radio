//! The PHY of one association, its format and its channel width, and the
//! elements its request carries.
use oer_protocols_ieee80211_contracts_lower_mac::{PhyFormat, Width};
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::coexistence::HtWidth;
use oer_protocols_ieee80211_wire::he::HeCapabilities;
use oer_protocols_ieee80211_wire::ht::{
    HT_CAPABILITY_IE_LEN, HtLocalCapabilities, HtPeerCapabilities, ht_capability_element,
};
use oer_protocols_ieee80211_wire::station::{
    AssociationCapabilities, AssociationPhyElements, HeUlMuPowerCapability,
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

    /// The HT Capabilities element of a station of `local` in this mode and `band`, none of a non-HT
    /// one; to an access point of which `peer` was heard, with the shorter A-MPDU of the two and the
    /// longer time between two of its MPDUs.
    pub const fn ht_capability(
        self,
        local: HtLocalCapabilities,
        band: Band,
        peer: Option<HtPeerCapabilities>,
    ) -> Option<[u8; HT_CAPABILITY_IE_LEN]> {
        match self.format {
            PhyFormat::NonHt => None,
            PhyFormat::Ht | PhyFormat::He => {
                Some(ht_capability_element(local, band, self.ht_width(), peer))
            }
        }
    }

    /// The width that such an element says.
    pub const fn ht_width(self) -> HtWidth {
        match self.width {
            Width::Mhz20 => HtWidth::Mhz20,
            Width::Mhz40 => HtWidth::Mhz40,
        }
    }
}

/// What a linked peer receives, by the format of the link: each has what the one
/// before it has, and more.
///
/// An HE peer is an HT one too. SOURCE: IEEE Std 802.11-2024, 4.3.16, for the
/// 2.4 GHz band.
///
/// `H` is what the link's holder keeps of an HE peer: [`HePeer`], or a station more beside it, of its association.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerFormat<H = HePeer> {
    /// Non-HT, at 20 MHz.
    NonHt,
    /// HT at `width`.
    Ht {
        width: Width,
        ht: HtPeerCapabilities,
    },
    /// HE at 20 MHz.
    He { ht: HtPeerCapabilities, he: H },
}

/// What an HE peer has besides HT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HePeer {
    pub capabilities: HeCapabilities,
    /// Whether it may be sent HE ER SU: each HE station receives it (IEEE Std 802.11-2024, 27.1.1), and an access point
    /// may say that its own reception is off (9.4.2.248).
    pub extended_range_single_user_permitted: bool,
}

impl<H> PeerFormat<H> {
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
    pub const fn he(&self) -> Option<&H> {
        match self {
            Self::NonHt | Self::Ht { .. } => None,
            Self::He { he, .. } => Some(he),
        }
    }

    /// The same format, of an HE peer with what `of` takes of it.
    pub fn map<T>(&self, of: impl FnOnce(&H) -> T) -> PeerFormat<T> {
        match self {
            Self::NonHt => PeerFormat::NonHt,
            Self::Ht { width, ht } => PeerFormat::Ht {
                width: *width,
                ht: *ht,
            },
            Self::He { ht, he } => PeerFormat::He {
                ht: *ht,
                he: of(he),
            },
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
    /// HE at 20 MHz, with the HE UL-MU power capability its request carries.
    He {
        peer: HtPeerCapabilities,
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

    /// The elements that the request carries in `band`: an HT request the HT element of its
    /// width, by what the access point said; an HE one that element at 20 MHz, its HE element and its
    /// power elements.
    pub const fn elements(
        self,
        capabilities: &AssociationCapabilities,
        band: Band,
    ) -> AssociationPhyElements<'_> {
        let local = capabilities.ht;
        match self {
            Self::NonHt => AssociationPhyElements::NonHt,
            Self::Ht { peer, .. } => AssociationPhyElements::Ht {
                ht_capability: ht_capability_element(
                    local,
                    band,
                    self.mode().ht_width(),
                    Some(peer),
                ),
            },
            Self::He {
                peer,
                he_ul_mu_power,
            } => AssociationPhyElements::He {
                ht_capability: ht_capability_element(local, band, HtWidth::Mhz20, Some(peer)),
                he_capability: &capabilities.he,
                he_ul_mu_power,
            },
        }
    }
}

#[cfg(test)]
mod tests;
