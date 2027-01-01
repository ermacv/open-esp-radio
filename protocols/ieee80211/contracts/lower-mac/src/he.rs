//! The station interface's HE association, which the backend's MAC
//! follows ([`ValueCommand::SetHe`](crate::ValueCommand::SetHe)).
//!
//! A color that the network changes to comes by itself ([`StationHe::Color`]). The association
//! is set in two stages, in the order the pinned vendor station sets it:
//! the BSS before authentication ([`StationHe::Bss`],
//! `libnet80211.a[wl_cnx.o]::cnx_connect_to_bss`), the association after
//! the Association Response ([`StationHe::He`],
//! `ieee80211_parse_hecap`, `ieee80211_parse_heopr` and `ic_set_sta`).

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_wire::he::{HeOperation, HePeerState};
use oer_protocols_ieee80211_wire::management::{AidField, AssociationId};
use oer_protocols_ieee80211_wire::multiple_bssid::BssidSet;

use oer_protocols_ieee80211_wire::he::{BssColor, BssColorInformation, MaxCoHostedBssidIndicator};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;

/// The HE state of the station's interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StationHe {
    /// No HE BSS: the MAC matches no HE BSS and holds nothing of an association,
    /// its identifier included, so that it answers no Trigger; the BSS color is
    /// zero, for the interface's own transmissions too. The HE state is that of
    /// the MAC's start. A join of a BSS without HE starts with it, as one
    /// HE association ends with it.
    Off,
    /// Before authentication with an HE BSS, or with any BSS of a set of BSSIDs, whose beacons come from another
    /// address: HE BSSID matching on, the
    /// color bitmap cleared and the BSS color the scan heard, which the
    /// station's HE transmissions carry ([`HeBssColor::UNUSED`] where it heard none).
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_A_SET_OF_BSSIDS_BESIDE_HE_20270101: its MAC passes the beacons of a set beside the
    /// words of HE alone; a station that joins by HT is answered as before beside them
    /// (HW_WIFIMAC_ANSWERS_OF_HT_BESIDE_THE_WORDS_OF_HE_20270101).
    Bss {
        /// The color that the scan heard.
        color: HeBssColor,
        /// The BSS's place in its set, where it is in one.
        set: Option<BssidSet>,
    },
    /// After the HE BSS's Association Response: its HE parameters (its BSS
    /// color included, which replaces the scan's for the MAC and the
    /// station's HE transmissions), the AID and the minimum MPDU start
    /// spacing.
    He(HeAssociation),
    /// In a standing association: its BSS has this color from now on, as a later HE Operation or an
    /// announced change says (IEEE Std 802.11-2024, 26.11.4). Nothing else of the association changes, nor
    /// how the reports of a sounding go. Behind [`Self::Off`] it says nothing.
    Color(HeBssColor),
}

/// How the station's reports of a sounding go, as its link allows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SoundingReport {
    /// A good link: the lowest index of a high-throughput format.
    LowestIndex,
    /// A bad link to a peer that takes both: HE with DCM, in the extended-range
    /// format.
    DcmExtendedRange,
    /// A bad link otherwise: OFDM at 6 Mb/s.
    Ofdm6M,
}

/// Whether an HE BSS's color is in use, as its HE Operation's BSS Color
/// Disabled subfield says (IEEE 802.11-2024, 9.4.2.248).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BssColorUse {
    /// The color is disabled: it tells no BSS's PPDUs from another's.
    Disabled,
    /// The color is in use.
    Enabled,
}

/// Whether an HE BSS's color is partial, as its Partial BSS Color subfield
/// says (IEEE 802.11-2024, 9.4.2.248).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BssColorScope {
    /// The whole color.
    Full,
    /// A partial color.
    Partial,
}

/// The BSS color of an HE BSS as its HE Operation names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeBssColor {
    color: BssColor,
    used: BssColorUse,
    scope: BssColorScope,
}

impl HeBssColor {
    /// Of a BSS that has none: it is without HE.
    pub const UNUSED: Self = Self {
        color: BssColor::from_field(U8::ZERO),
        used: BssColorUse::Disabled,
        scope: BssColorScope::Full,
    };

    /// The color that `operation` names.
    pub const fn of(operation: &HeOperation) -> Self {
        Self::named(operation.fields.color_information())
    }

    /// The color that the field `named` holds, of a beacon of the BSS.
    pub const fn named(named: BssColorInformation) -> Self {
        Self {
            color: BssColor::from_field(named.color()),
            used: if named.disabled() {
                BssColorUse::Disabled
            } else {
                BssColorUse::Enabled
            },
            scope: if named.partial() {
                BssColorScope::Partial
            } else {
                BssColorScope::Full
            },
        }
    }

    /// This BSS's color once an announced change to `color` is there: in use, and partial as the one before
    /// (IEEE Std 802.11-2024, 26.17.3.4). The announcement says nothing of either; the next HE Operation does.
    #[must_use]
    pub const fn changed_to(self, color: BssColor) -> Self {
        Self {
            color,
            used: BssColorUse::Enabled,
            scope: self.scope,
        }
    }

    /// The color, whether it is in use and whether it is partial.
    pub const fn get(&self) -> (BssColor, BssColorUse, BssColorScope) {
        (self.color, self.used, self.scope)
    }

    /// The color that the station's HE PPDUs carry: the one that the access point names, while its use is
    /// disabled too (IEEE Std 802.11-2024, 26.11.4, NOTE 5). Disabled, it tells nobody any more whose a
    /// PPDU is.
    ///
    /// SOURCE(esp32s31): the vendor sends zero then: complete `libpp[hal_mac_ctl.o]::hal_he_get_bss_color`
    /// returns zero where the color's enable is clear.
    pub const fn transmit_color(&self) -> BssColor {
        self.color
    }
}

/// What the backend's MAC needs of an HE20 association: the access point's
/// HE parameters from its Association Response, the station's association
/// identifier and the access point's minimum MPDU start spacing. Each value
/// lies within its field's range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeAssociation {
    color: HeBssColor,
    association_id: AssociationId,
    minimum_mpdu_start_spacing: MinimumMpduStartSpacing,
    packet_padding: oer_protocols_ieee80211_wire::he::HePacketPaddings,
    default_packet_extension: oer_protocols_ieee80211_wire::he::DefaultPeDuration,
    max_co_hosted_bssid_indicator: Option<MaxCoHostedBssidIndicator>,
    extended_range_single_user_disabled: bool,
    set: Option<BssidSet>,
}

/// Why an HE20 association's values are none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeAssociationError {
    /// The AID is outside 1 to 2007 (IEEE Std 802.11-2024, 9.4.1.8).
    AssociationId(AidField),
    /// The Max Co-Hosted BSSID Indicator is above 8: a co-hosted set of
    /// more than 2^8 BSSIDs, whose mask the MAC's eight-bit field cannot
    /// hold.
    MaxCoHostedBssidIndicator(MaxCoHostedBssidIndicator),
}

impl HeAssociation {
    /// The largest Max Co-Hosted BSSID Indicator.
    pub const MAX_CO_HOSTED_BSSID_INDICATOR: u8 = 8;

    /// The association of `peer` with AID `association_id` and the access
    /// point's minimum MPDU start spacing code.
    pub const fn new(
        peer: &HePeerState,
        association_id: AidField,
        minimum_mpdu_start_spacing: MinimumMpduStartSpacing,
    ) -> Result<Self, HeAssociationError> {
        let Some(association_id) = AssociationId::from_field(association_id) else {
            return Err(HeAssociationError::AssociationId(association_id));
        };
        if let Some(indicator) = peer.max_co_hosted_bssid_indicator
            && indicator.get() > Self::MAX_CO_HOSTED_BSSID_INDICATOR
        {
            return Err(HeAssociationError::MaxCoHostedBssidIndicator(indicator));
        }
        Ok(Self {
            color: HeBssColor::named(peer.operation.color_information()),
            association_id,
            minimum_mpdu_start_spacing,
            packet_padding: peer.packet_padding,
            default_packet_extension: peer.default_packet_extension_duration(),
            max_co_hosted_bssid_indicator: peer.max_co_hosted_bssid_indicator,
            extended_range_single_user_disabled: peer.extended_range_single_user_disabled(),
            set: None,
        })
    }

    /// The BSS color of the Association Response's HE Operation.
    pub const fn color(&self) -> HeBssColor {
        self.color
    }

    /// The same association in the color `color`.
    #[must_use]
    pub const fn in_color(self, color: HeBssColor) -> Self {
        Self { color, ..self }
    }

    /// The same association with a BSS that has this place in a set of BSSIDs, or is in none.
    #[must_use]
    pub const fn in_set(self, set: Option<BssidSet>) -> Self {
        Self { set, ..self }
    }

    /// The BSS's place in its set of BSSIDs, where it is in one.
    pub const fn set(&self) -> Option<BssidSet> {
        self.set
    }

    /// The station's AID.
    pub const fn association_id(&self) -> AssociationId {
        self.association_id
    }

    /// The access point's minimum MPDU start spacing.
    pub const fn minimum_mpdu_start_spacing(&self) -> MinimumMpduStartSpacing {
        self.minimum_mpdu_start_spacing
    }

    /// The packet padding that the access point asks for of each constellation.
    pub const fn packet_padding(&self) -> oer_protocols_ieee80211_wire::he::HePacketPaddings {
        self.packet_padding
    }

    /// The HE Operation's default PE duration.
    pub const fn default_packet_extension(
        &self,
    ) -> oer_protocols_ieee80211_wire::he::DefaultPeDuration {
        self.default_packet_extension
    }

    /// The HE Operation's Max Co-Hosted BSSID Indicator, 0 to 8, when it
    /// announces a co-hosted BSS.
    pub const fn max_co_hosted_bssid_indicator(&self) -> Option<MaxCoHostedBssidIndicator> {
        self.max_co_hosted_bssid_indicator
    }

    /// Whether the HE Operation disables ER SU PPDUs.
    pub const fn extended_range_single_user_disabled(&self) -> bool {
        self.extended_range_single_user_disabled
    }
}

#[cfg(test)]
mod tests;
