use super::*;
use crate::Ieee80211Capabilities;

/// The capabilities record of a backend of these tests.
const CAPS: crate::LowerMacCapabilities = crate::LowerMacCapabilities {
    bands: crate::Band::Ghz2_4.set(),
    formats: crate::FormatWidths {
        non_ht: crate::Width::Mhz20.set(),
        ht: crate::Width::Mhz20.set(),
        he: crate::Width::Mhz20.set(),
    },
    rates: crate::RateSupport {
        dsss_cck: crate::Support::Supported,
        ofdm: crate::Support::Supported,
        ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
        he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),

        he_dcm: crate::Support::Unsupported,
        he_ldpc: crate::Support::Unsupported,
        spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
    },
    ampdu: crate::AmpduCapabilities::NONE,
    max_mpdu_length: crate::MpduOctets::constant::<2304>(),
    tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
    individual_no_ack: crate::PhyFormat::NonHt.set(),
    station_receive_filters: crate::ReceiveRule::BSS_MEMBER,
    access_point_receive_filters: crate::ReceiveRule::BSS_MEMBER,
    rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
    rx_block_ack_max_window: Some(
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
    ),
    rx_amsdu_in_ampdu: true,
    edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
    edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
    edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
};

/// The backend of these tests.
struct Sourced;
impl Ieee80211Capabilities for Sourced {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: crate::LowerMacCapabilities = CAPS;
}
/// An access point's rule prints as its filter.
#[test]
fn an_access_points_receive_rule_prints_its_filter() {
    let filter =
        SupportedFilter::<Sourced, AccessPoint>::new(crate::ReceiveRule::BSS_MEMBER).unwrap();
    let rule = AccessPointReceive { filter };
    assert_eq!(
        std::format!("{rule:?}"),
        std::format!("AccessPointReceive {{ filter: {filter:?} }}")
    );
}
