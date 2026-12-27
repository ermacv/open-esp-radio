//! What the MAC is told of the HE BSS that the station joins: the contract's three states over the
//! block's three operations, the vendor's in his order.
//!
//! Not whole yet: an association that ends leaves its identifier in the MAC, as the vendor does, until the block's
//! reset or the next one's.

use oer_ip_espressif_wifi_mac_block::registers::{
    ersu_and_vht_control::AutoAckAllowErsu,
    multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
};
use oer_ip_espressif_wifi_mac_block::{
    MacAssociationId, MacHeAssociation, MacHeBssColor, MacHeDefaultPacketExtension,
    MacHePacketPadding, MacHePacketPaddings, MacHePeerConfig, MacMinimumMpduStartSpacing,
};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_protocols_ieee80211_contracts_lower_mac::{
    BssColorScope, BssColorUse, HeAssociation, HeBssColor, StationHe,
};
use oer_protocols_ieee80211_wire::he::{DefaultPeDuration, HePacketPadding, HePacketPaddings};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{mac::WifiMacHal, registers::MacPlacement};

/// Write the HE state `he` of the station's interface.
pub fn set<M: MacPlacement>(mac: &mut WifiMacHal<'_, M>, he: StationHe) {
    match he {
        StationHe::Off => mac.clear_he_association(),
        StationHe::Bss(color) => {
            let (color, enabled, partial) = colored(color);
            mac.connect_he_bss(color, enabled, partial);
        }
        StationHe::He(association) => {
            mac.install_he_association(associated(&association));
        }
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

/// The association in the MAC's words.
fn associated(association: &HeAssociation) -> MacHeAssociation {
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
            // Eight at the most, as the contract's association is made.
            max_co_hosted_bssid_indicator: association
                .max_co_hosted_bssid_indicator()
                .map(|indicator| Index::residue(usize::from(indicator.get()))),
            extended_range_single_user: if association.extended_range_single_user_disabled() {
                AutoAckAllowErsu::Disallowed
            } else {
                AutoAckAllowErsu::Allowed
            },
        },
        association_id: MacAssociationId::at(association.association_id().index()),
        minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing::code(spacing),
    }
}

#[cfg(test)]
mod tests;
