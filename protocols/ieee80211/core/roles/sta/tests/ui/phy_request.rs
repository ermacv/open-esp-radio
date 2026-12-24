#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{
    Band, FormatWidths, Ieee80211Capabilities, LowerMacCapabilities,
    PhyFormat, RateSupport, ReceiveRule, Support, Width,
};
use oer_portable_values_bounded::Set;
use oer_protocols_ieee80211_core_roles_sta::association::StaPhyRequest;

/// A capability offering non-HT at 20 MHz, HT at 20 and 40 MHz and HE at
/// 20 MHz.
pub struct HtWideHeNarrow;

impl Ieee80211Capabilities for HtWideHeNarrow {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: Support::Supported,
            ofdm: Support::Supported,
            ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
            he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
            he_dcm: Support::Supported,
            he_ldpc: Support::Supported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>()),
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
    };
}

/// HE alone at 20 MHz: offered, and the constant builds.
pub const HE_AT_20_MHZ: StaPhyRequest<HtWideHeNarrow> =
    match StaPhyRequest::new(PhyFormat::He.set(), Width::Mhz20) {
        Ok(request) => request,
        Err(_) => panic!("HE alone at 20 MHz is not offered"),
    };

/// HT and HE up to 40 MHz: HT is offered at 40 MHz, and the constant builds.
pub const HT_AND_HE_AT_40_MHZ: StaPhyRequest<HtWideHeNarrow> =
    match StaPhyRequest::new(PhyFormat::Ht.set().union(PhyFormat::He.set()), Width::Mhz40) {
        Ok(request) => request,
        Err(_) => panic!("HT and HE up to 40 MHz are not offered"),
    };

/// HE alone at 40 MHz: the capability offers HE at 20 MHz only.
#[cfg(ui_reject)]
pub const HE_AT_40_MHZ: StaPhyRequest<HtWideHeNarrow> =
    match StaPhyRequest::new(PhyFormat::He.set(), Width::Mhz40) {
        Ok(request) => request,
        Err(_) => panic!("the capability offers no HE at 40 MHz"), // ui-error: E0080: evaluation panicked: the capability offers no HE at 40 MHz
    };

/// The empty set: a request admits some format.
#[cfg(ui_reject)]
pub const NO_FORMAT: StaPhyRequest<HtWideHeNarrow> =
    match StaPhyRequest::new(Set::<PhyFormat>::EMPTY, Width::Mhz20) {
        Ok(request) => request,
        Err(_) => panic!("a request admits no format"), // ui-error: E0080: evaluation panicked: a request admits no format
    };
