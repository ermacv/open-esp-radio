//! The sender's capabilities, and the air's rates of the service's.
use oer_hil_services_radio_pair as service;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Band, FormatWidths, Ieee80211Capabilities, LowerMacCapabilities, PhyFormat, PhyRate,
    RateSupport, ReceiveRule, Support, Width,
};
use oer_protocols_ieee80211_wire::phy::{
    Dcm, DsssPreamble, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate,
    LegacyRate, PpduBandwidth, SpatialStreams,
};
use service::Rate;

/// The capabilities the probe's rates, contention and lifetime are checked
/// against: the chip's backoff field; non-HT, HT and HE rates of one stream.
pub(super) struct Caps;

impl Ieee80211Capabilities for Caps {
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
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: HeMcs::new(9),
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Unsupported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: super::installed::ampdu(super::transmit::MOST_SUBFRAMES),
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<
            { super::transmit::BYTES },
        >(),
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: oer_soc_espressif_esp32s31_drivers_radio_ieee80211::RX_AMSDU_IN_AMPDU,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The air's rate of the service's rate.
pub(super) const fn air(rate: Rate) -> LegacyRate {
    match rate {
        Rate::Dsss1M => LegacyRate::Dsss1M,
        Rate::Dsss2M => LegacyRate::Dsss2M(DsssPreamble::Long),
        Rate::Cck5M5 => LegacyRate::Cck5M5(DsssPreamble::Long),
        Rate::Cck11M => LegacyRate::Cck11M(DsssPreamble::Long),
        Rate::Ofdm6M => LegacyRate::Ofdm6M,
        Rate::Ofdm9M => LegacyRate::Ofdm9M,
        Rate::Ofdm12M => LegacyRate::Ofdm12M,
        Rate::Ofdm18M => LegacyRate::Ofdm18M,
        Rate::Ofdm24M => LegacyRate::Ofdm24M,
        Rate::Ofdm36M => LegacyRate::Ofdm36M,
        Rate::Ofdm48M => LegacyRate::Ofdm48M,
        Rate::Ofdm54M => LegacyRate::Ofdm54M,
    }
}

/// The rate of a stream's singles; `None` for an MCS HE does not have.
pub(super) fn single_air(rate: service::SingleAir) -> Option<PhyRate> {
    match rate {
        service::SingleAir::Legacy(rate) => Some(PhyRate::Legacy(air(rate))),
        service::SingleAir::He(rate) => he(rate).map(PhyRate::He),
    }
}

/// The rate of a stream's aggregates; `None` for an MCS the format does not
/// have.
pub(super) fn ampdu_air(rate: service::AmpduAir) -> Option<PhyRate> {
    match rate {
        service::AmpduAir::Ht(rate) => ht(rate).map(PhyRate::Ht),
        service::AmpduAir::He(rate) => he(rate).map(PhyRate::He),
    }
}

/// The HT rate of the service's.
fn ht(rate: service::HtAir) -> Option<HtRate> {
    HtRate::new(
        HtMcs::new(rate.mcs)?,
        match rate.width {
            service::Width::Mhz20 => PpduBandwidth::Mhz20,
            service::Width::Mhz40 => PpduBandwidth::Mhz40,
        },
        match rate.guard {
            service::Guard::Long => HtGuardInterval::Normal,
            service::Guard::Short => HtGuardInterval::Short,
        },
    )
}

/// The HE rate of the service's.
fn he(rate: service::HeAir) -> Option<HeRate> {
    HeRate::new(
        HeMcs::new(rate.mcs)?,
        SpatialStreams::ONE,
        PpduBandwidth::Mhz20,
        match rate.guard {
            service::HeGuard::Ltf2xNs800 => HeGiLtf::Ltf2xGi800Ns,
            service::HeGuard::Ltf2xNs1600 => HeGiLtf::Ltf2xGi1600Ns,
            service::HeGuard::Ltf4xNs3200 => HeGiLtf::Ltf4xGi3200Ns,
        },
        FecCoding::Bcc,
        Dcm::NotUsed,
    )
}
