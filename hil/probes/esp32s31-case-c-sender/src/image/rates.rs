//! The sender's capabilities, and the air's rates of the service's.
use oer_hil_services_radio_pair as service;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, Ieee80211Capabilities, LowerMacCapabilities, PhyRate,
};
use oer_protocols_ieee80211_wire::phy::{
    Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, LegacyRate,
    PpduBandwidth, SpatialStreams,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::capabilities::CAPS;
use service::Rate;

/// What the probe takes of the port: all of its forms, aggregates of its own buffers. Built with
/// `ht40` it sends HT at 40 MHz too.
pub(super) struct Caps;

impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        ampdu: AmpduCapabilities {
            max_subframes: super::transmit::MOST_SUBFRAMES,
            ..CAPS.ampdu
        },
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<
            { super::transmit::BYTES },
        >(),
        // The port sends at 20 MHz alone, since the MAC does not mind the second channel. The pair
        // needs a sender at 40 MHz for the receiver, which does receive so, and has the channel to
        // itself.
        #[cfg(feature = "ht40")]
        rates: oer_protocols_ieee80211_contracts_lower_mac::RateSupport {
            ht_widths: CAPS.formats.ht,
            ..CAPS.rates
        },
        ..CAPS
    };
}

/// The air's rate of the service's rate.
pub(super) const fn air(rate: Rate) -> LegacyRate {
    match rate {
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
