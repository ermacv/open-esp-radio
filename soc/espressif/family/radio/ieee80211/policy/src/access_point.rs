//! The Espressif access point's local advertisement: the capabilities,
//! rates and WMM parameters its beacons, probe responses and association
//! responses announce.
//!
//! SOURCE(esp32s31): the archive access point's reviewed profile
//! (`open-esp-radio-rs` da26f64c3,
//! `crates/roles/esp32s31/ieee80211/ap/src/profile.rs`), on which WPA2
//! stations associated on hardware: the legacy rates 1, 2, 5.5 and 11 Mbit/s basic with the OFDM set; the
//! vendor's WMM access-category parameters; ESS, Short Preamble and Short
//! Slot Time capability information.

use oer_portable_values_bounded::bits::U16;
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
use oer_protocols_ieee80211_wire::{
    ap::profile::{Advertisement, LegacyRates},
    extensions::wmm::WmmParameterSet,
    he::{
        DefaultPeDuration, HeAdvertisement, HeLocalCapabilities, HeMacCapabilities,
        HeMcsNssSupport, HeOperationFields, HePhyCapabilities,
    },
};

use crate::station::{PADDING_16_US, ht_capabilities};

/// What an access point over a port of `K` says of its HE, which its networks of 20 MHz have.
///
/// Its HE Capabilities have a zero in each field but these: HE-MCS 0 to 9 of one stream by BCC, 16 us of packet padding, as
/// [our station](crate::station::he_capability); and +HTC-HE with OM Control, which each HE access point takes
/// (IEEE Std 802.11-2024, 26.9.1). By the latter a client says how wide and by how many streams it receives, and that it
/// answers no Trigger: one stream of 20 MHz and no Trigger is all that it is ever sent, and it can ask for no less, so
/// the field is read by nobody. SOURCE(esp32s31): HW_WIFIMAC_HT_CONTROL_RECEIVED_20270101.
///
/// Its HE Operation: 16 us of extension in an answer to a TRS, of which it sends none; no RTS by the length of a TXOP; HE ER SU
/// received; HE-MCS 0 to 7 of one stream from everybody, which each HE station has. It has no MU EDCA, no UORA and no Spatial Reuse
/// Parameter Set, so a client contends as in HT.
///
/// DEPARTURE: IEEE Std 802.11-2024, 27.1.1, has an HE access point send HE MU PPDUs (DL OFDMA) and receive
/// HE TB PPDUs (UL OFDMA) over every resource unit of its width. This one serves each client alone, by HE SU
/// PPDUs of the whole 20 MHz, and sends no Trigger. No way to send HE MU is known of the MAC, and of HE TB it
/// received none (HW_WIFIMAC_NO_ANSWER_TO_A_TRIGGER_RECEIVED_20261231). HE Capabilities has no field that says
/// that OFDMA is not there, and a client waits for neither: it contends as in HT.
/// 26.8.1 has it set TWT Responder Support to one in HE Capabilities and in Extended Capabilities. The
/// responder is not made yet, so it says zero in both, and a client asks for no TWT.
/// 27.1.1 asks for HE ER SU both ways too: the MAC sends and receives it
/// (HW_WIFIMAC_HE_ER_SU_LDPC_AND_1X_LTF_20261231), and no rate of ours chooses it.
/// The owner's word, 2027-01-01.
const fn he<K: Ieee80211Capabilities>() -> HeAdvertisement {
    let streams = K::CAPS.he_one_stream();
    HeAdvertisement::new(
        HeLocalCapabilities {
            mac: HeMacCapabilities::from_bytes([0; 6])
                .with_htc_he(true)
                .with_om_control(true),
            phy: HePhyCapabilities::from_bytes([0; 11]).with_nominal_padding(PADDING_16_US),
            receive: streams,
            transmit: streams,
        },
        HeOperationFields::from_bytes([0; 6])
            .with_default_pe(DefaultPeDuration::Us16)
            .with_rts_threshold(NO_RTS_BY_TXOP),
        HeMcsNssSupport::Mcs0To7,
    )
}

/// The TXOP Duration RTS Threshold that switches the rule off (IEEE Std 802.11-2024, 26.2.1).
const NO_RTS_BY_TXOP: U16<10> = U16::constant::<1023>();

/// What an access point over a port of `K` announces, whose receive side has `BUFFERS` of a frame each and receives a
/// frame of `LONGEST` octets at the most: its HT capabilities are made of what the port does, as a
/// [station's](crate::station::ht_capabilities) are, so it says nothing that the port has not.
pub const fn advertisement<K: Ieee80211Capabilities, const BUFFERS: usize, const LONGEST: usize>()
-> Advertisement {
    const {
        let Some(advertisement) = Advertisement::new(
            LegacyRates::DSSS_BASIC,
            ht_capabilities::<K, BUFFERS, LONGEST>(),
            // What the clients contend by.
            WmmParameterSet::WMM_DEFAULT,
            // ESS, Short Preamble and Short Slot Time. Privacy follows the
            // access point's security.
            oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([
                0x21, 0x04,
            ]),
        ) else {
            panic!("the advertisement leaves Privacy to the security mode");
        };
        if K::CAPS.formats.he.is_empty() {
            advertisement
        } else {
            advertisement.with_he(he::<K>())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_values_bounded::Set;
    use oer_protocols_ieee80211_contracts_lower_mac::{
        FormatWidths, LowerMacCapabilities, RateSupport, Width,
    };
    use oer_protocols_ieee80211_testing_model::ModelCaps;
    use oer_protocols_ieee80211_wire::ht::{
        HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities,
    };
    use oer_protocols_ieee80211_wire::{he::BssColor, phy::HeMcs};

    /// A port of long guard intervals alone.
    struct Long;
    impl Ieee80211Capabilities for Long {
        const CAPS: LowerMacCapabilities = LowerMacCapabilities {
            rates: RateSupport {
                ht_short_guard: Set::EMPTY,
                ..ModelCaps::CAPS.rates
            },
            ..ModelCaps::CAPS
        };
    }

    /// An access point announces what its port and its buffers bear, by the vendor's own octets where they bear all of
    /// it: SM power save disabled, DSSS and CCK at 40 MHz, both short guard intervals, and an A-MPDU of 65 535 octets.
    #[test]
    fn an_access_point_says_what_its_port_does() {
        let says = |info, ampdu| {
            HtLocalCapabilities::new(
                HtCapabilityInfo::from_bytes(info),
                HtAmpduParameters::from_bytes([ampdu]),
            )
        };
        let whole = advertisement::<ModelCaps, 56, 4_928>();
        assert_eq!(whole.ht, says([0x6c, 0x10], 3));
        let less = advertisement::<Long, 6, 4_928>();
        assert_eq!(less.ht, says([0x0c, 0x10], 0));
    }

    /// The clients contend by what the WMM specification gives a station, and the count of the set's changes begins at
    /// nought.
    #[test]
    fn the_clients_contend_by_the_default_of_wmm() {
        let wmm = advertisement::<ModelCaps, 56, 4_928>().wmm;
        assert_eq!(wmm, WmmParameterSet::WMM_DEFAULT);
    }

    /// A port with HE, one without.
    struct Of<const HE: bool>;
    impl<const HE: bool> Ieee80211Capabilities for Of<HE> {
        const CAPS: LowerMacCapabilities = LowerMacCapabilities {
            rates: RateSupport {
                he_max_mcs: HeMcs::new(9),
                ..ModelCaps::CAPS.rates
            },
            formats: FormatWidths {
                he: if HE { Width::Mhz20.set() } else { Set::EMPTY },
                ..ModelCaps::CAPS.formats
            },
            ..ModelCaps::CAPS
        };
    }

    /// The octets that the owner saw: one stream of HE-MCS 0 to 9 at 20 MHz, +HTC-HE with OM Control, 16 us of padding, and
    /// neither TWT nor LDPC; then the network's, of color 37, its thresholds off and HE-MCS 0 to 7 asked of everybody. An
    /// access point over a port without HE says nothing of it.
    #[test]
    fn an_access_point_says_of_he_what_it_serves() {
        let he = |advertisement: Advertisement| {
            let color = BssColor::new(37)?;
            Some(*advertisement.he?.network(color).elements())
        };
        assert_eq!(
            he(advertisement::<Of<true>, 56, 4_928>()),
            Some([
                255, 22, 35, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80, 0, 0xfd, 0xff,
                0xfd, 0xff, 255, 7, 36, 0xf4, 0x3f, 0, 37, 0xfc, 0xff,
            ])
        );
        assert_eq!(he(advertisement::<Of<false>, 56, 4_928>()), None);
    }
}
