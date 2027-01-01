//! What the MAC is told of the HE BSS that the station joins: the contract's four words over the
//! block's four operations, the vendor's in his order.

use crate::client::OpenMac;
use crate::places::MacPlaces;
use oer_ip_espressif_wifi_mac_block::registers::{
    ersu_and_vht_control::AutoAckAllowErsu,
    multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
};
use oer_ip_espressif_wifi_mac_block::{
    MacAssociationId, MacBeamformingReportRate, MacBssidSet, MacHeAssociation, MacHeBssColor,
    MacHeDefaultPacketExtension, MacHeNetwork, MacHePacketPadding, MacHePacketPaddings,
    MacHePeerConfig, MacMinimumMpduStartSpacing,
};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_protocols_ieee80211_contracts_lower_mac::{
    BssColorScope, BssColorUse, HeAssociation, HeBssColor, SoundingReport, StationHe,
};
use oer_protocols_ieee80211_wire::he::{DefaultPeDuration, HePacketPadding, HePacketPaddings};
use oer_protocols_ieee80211_wire::multiple_bssid::BssidSet;

/// Write the HE state `he` of the station's interface.
pub fn set<M: MacPlaces>(mac: &mut OpenMac<M>, he: StationHe) {
    match he {
        StationHe::Off => mac.mac_mut().clear_he_association(),
        StationHe::Bss { color, set } => {
            let (color, enabled, partial) = colored(color);
            mac.mac_mut().connect_he_bss(color, enabled, partial);
            if let Some(set) = set {
                mac.mac_mut().join_bssid_set(in_set(set));
            }
        }
        StationHe::He { association, set } => {
            mac.mac_mut()
                .install_he_association(associated(&association, set));
        }
        StationHe::Color(color) => {
            let (color, enabled, partial) = colored(color);
            mac.mac_mut().set_he_bss_color(enabled, color, partial);
        }
    }
}

/// Write how the station's reports of a sounding go.
pub fn report<M: MacPlaces>(mac: &mut OpenMac<M>, report: SoundingReport) {
    mac.mac_mut()
        .set_beamforming_report_rate(report_rate(report));
}

/// The MAC's rate of `report`.
pub const fn report_rate(report: SoundingReport) -> MacBeamformingReportRate {
    match report {
        SoundingReport::LowestIndex => MacBeamformingReportRate::LowestIndex,
        SoundingReport::DcmExtendedRange => MacBeamformingReportRate::DcmExtendedRange,
        SoundingReport::Ofdm6M => MacBeamformingReportRate::Ofdm6M,
    }
}

const fn colored(color: HeBssColor) -> (MacHeBssColor, BssColorEnable, PartialBssColorEnable) {
    let (color, used, scope) = color.get();
    (
        MacHeBssColor::from_bits(U32::field::<0>(color.get() as u32)),
        match used {
            BssColorUse::Enabled => BssColorEnable::Enabled,
            BssColorUse::Disabled => BssColorEnable::Disabled,
        },
        match scope {
            BssColorScope::Partial => PartialBssColorEnable::Enabled,
            BssColorScope::Full => PartialBssColorEnable::Disabled,
        },
    )
}

const fn padded(asked: HePacketPaddings) -> MacHePacketPaddings {
    const fn one(padding: HePacketPadding) -> MacHePacketPadding {
        match padding {
            HePacketPadding::None => MacHePacketPadding::None,
            HePacketPadding::Us8 => MacHePacketPadding::Us8,
            HePacketPadding::Us16 => MacHePacketPadding::Us16,
        }
    }
    MacHePacketPaddings {
        bpsk: one(asked.bpsk),
        qpsk: one(asked.qpsk),
        qam16: one(asked.qam16),
        qam64: one(asked.qam64),
        qam256: one(asked.qam256),
    }
}

/// The set in the MAC's words.
const fn in_set(set: BssidSet) -> MacBssidSet {
    let [.., transmitted] = set.transmitting().get().octets();
    let [.., network] = set.network().get().octets();
    MacBssidSet::new(set.size().exponent_less_one(), network, transmitted)
}

/// The association in the MAC's words.
fn associated(association: &HeAssociation, set: Option<BssidSet>) -> MacHeAssociation {
    let (bss_color, bss_color_enabled, partial_bss_color) = colored(association.color());
    let spacing = U32::field::<0>(u32::from(association.minimum_mpdu_start_spacing() as u8));
    MacHeAssociation {
        peer: MacHePeerConfig {
            packet_padding: padded(association.packet_padding()),
            default_packet_extension: match association.default_packet_extension() {
                DefaultPeDuration::Us0 => MacHeDefaultPacketExtension::None,
                DefaultPeDuration::Us4 => MacHeDefaultPacketExtension::Us4,
                DefaultPeDuration::Us8 => MacHeDefaultPacketExtension::Us8,
                DefaultPeDuration::Us12 => MacHeDefaultPacketExtension::Us12,
                // A reserved code asks for something we do not know: the longest gives it most.
                DefaultPeDuration::Us16
                | DefaultPeDuration::Reserved5
                | DefaultPeDuration::Reserved6
                | DefaultPeDuration::Reserved7 => MacHeDefaultPacketExtension::Us16,
            },
            bss_color,
            bss_color_enabled,
            partial_bss_color,
            extended_range_single_user: if association.extended_range_single_user_disabled() {
                AutoAckAllowErsu::Disallowed
            } else {
                AutoAckAllowErsu::Allowed
            },
        },
        network: match set {
            Some(set) => MacHeNetwork::Within(in_set(set)),
            // An indicator is eight at the most, as the contract's association is made.
            None => MacHeNetwork::Outside(
                association
                    .max_co_hosted_bssid_indicator()
                    .map(|indicator| Index::residue(usize::from(indicator.get()))),
            ),
        },
        association_id: MacAssociationId::at(association.association_id().index()),
        minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing::code(spacing),
    }
}

#[cfg(test)]
mod tests;
