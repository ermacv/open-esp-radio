//! What the port does at the most, stated once: the set that an image's own is made of and held
//! against.
//!
//! An image states the set of its port by leaving out of this one what it does not want, and its
//! buffers' figures:
//!
//! ```
//! use oer_protocols_ieee80211_contracts_lower_mac::{
//!     FormatWidths, Ieee80211Capabilities, LowerMacCapabilities, Width,
//! };
//! use oer_portable_values_bounded::Set;
//! use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::capabilities::{self, CAPS};
//!
//! /// A port of 20 MHz.
//! struct Narrow;
//! impl Ieee80211Capabilities for Narrow {
//!     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//!         formats: FormatWidths {
//!             ht: Width::Mhz20.set(),
//!             he: Set::EMPTY,
//!             ..CAPS.formats
//!         },
//!         ..CAPS
//!     };
//! }
//! capabilities::narrowed::<Narrow>();
//! ```
//!
//! Everything above the port is written over the image's set, so what it leaves out is neither
//! offered nor asked for, and [`Port::over`](crate::wifi::Port::over) builds for no set that names
//! what the port does not do ([`narrowed`]).

use oer_ip_espressif_wifi_mac_block::TX_TAIL_BYTES;
use oer_ip_espressif_wifi_mac_block::transmit::MAX_ENCODED_MPDU_LEN;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, AmpduLengthTable, Band, ChainLength, FormatWidths, Ieee80211Capabilities,
    LongestAmpdu, LowerMacCapabilities, MpduOctets, PhyFormat, RateSupport, ReceiveRule, Support,
    Width,
};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs, SpatialStreams};
use oer_protocols_ieee80211_wire::qos::Tid;

/// The longest A-MPDU at each rate: HT up to its longest PSDU (IEEE Std 802.11-2024, 9.4.2.54.3:
/// 2^16 - 1 octets) and HE as many. The rate's longest PPDU bounds both besides. The MAC itself sends
/// and receives a longer one of HE.
// SOURCE(esp32s31): HW_WIFIMAC_HE_SU_ABOVE_65535_OCTETS_20261230.
const AMPDU_LENGTHS: AmpduLengthTable =
    AmpduLengthTable::uniform(Some(LongestAmpdu::constant::<65_535>()));

/// What the port does at the most. A form that no run has shown over the MAC's queues is not here:
/// HE's LDPC, and HE at 40 MHz.
///
/// **What has no switch.** For these abilities of HE the vendor's code writes no register, so a port that
/// takes one up has nothing to set and a run to make:
///
/// - the reception of HE MU by units: the MAC takes a unit by the STA-IDs that an association writes;
/// - the reception of HE MU by MU-MIMO: the same, and no group;
/// - the reception of STBC: a board of ours took such frames without a word written;
/// - the reception of DCM: two boards of ours took it of each other with nothing written for it;
/// - a Multi-STA BlockAck to our frames: the vendor expects the MAC to take our part by the AID;
/// - the CQI: a kind of the sounding report, whose switches are on;
/// - spatial reuse: no threshold, group of colours or power in the vendor's code, and nobody knows of one
///   in the hardware.
///
/// Where that was searched is said by the source, so that nobody searches it again.
/// SOURCE(esp32s31): BLOB_S31_HE_ABILITIES_WITHOUT_A_SWITCH_20261231,
/// HIL_OPEN_HE20_STBC_NSTS_2026_07_30, HW_WIFIMAC_HE_SU_BY_DUAL_CARRIERS_20261231.
pub const CAPS: LowerMacCapabilities = LowerMacCapabilities {
    bands: Band::Ghz2_4.set(),
    formats: FormatWidths {
        non_ht: Width::Mhz20.set(),
        // DEPARTURE: IEEE Std 802.11-2024, 11.15.9: before a PPDU of 40 MHz a station shall sense both
        // channels. The MAC sends it into a busy second channel, neither narrower nor later, with one
        // end marked in the chain or with two. No setting that was tried makes it wait for that channel
        // alone, and the one word that is named for it (`hal_cca_set_snd20_cfg`) has no caller in the
        // vendor's `libpp`, `libnet80211` and `libphy`. By the owner's word (2026-12-27) HT goes at
        // 40 MHz all the same, where the access point allows it. The price: beside a neighbour that
        // fills the second channel without a gap, heard at -26 to -28 dBm, two chains of three had no
        // answer, and none was lost at 20 MHz.
        // SOURCE(esp32s31): HW_WIFIMAC_SECOND_CHANNEL_NOT_SENSED_20261224,
        // HW_WIFIMAC_TWO_ENDS_DO_NOT_NARROW_A_CHAIN_20261227, BLOB_MAC_CCA_SND20_20261103.
        // DEPARTURE: IEEE Std 802.11-2024, 10.6.6.6: a Control frame that answers an HT PPDU shall go as
        // wide as that PPDU. The MAC answers one of 40 MHz with 20 MHz, in the primary channel alone, and
        // no bit that was tried has it do otherwise. Under the vendor's firmware it answers so too. By the
        // owner's word (2026-12-30, and again 2026-12-31) 40 MHz stays. What it
        // costs beside a neighbour on the second channel, who does not hear the answer, is not measured.
        // SOURCE(esp32s31): HW_WIFIMAC_ANSWERS_40_MHZ_IN_THE_PRIMARY_CHANNEL_20261230,
        // HW_WIFIMAC_ANSWER_WIDTH_HAS_NO_BIT_20261230,
        // HW_WIFIMAC_THE_VENDORS_ANSWERS_40_MHZ_IN_THE_PRIMARY_CHANNEL_20261231.
        ht: Width::Mhz20.set().union(Width::Mhz40.set()),
        // DEPARTURE: IEEE Std 802.11-2024, 26.2.4: an HE station shall update its NAV by the TXOP field of
        // HE-SIG-A where the PPDU gave it no frame with a Duration. The MAC sets none, whatever the PPDU's
        // color. Under the vendor's firmware it sets none either, and no switch for it was found by the names
        // and texts of the vendor's `libpp`. By the owner's word (2026-12-31) HE stays. A PPDU whose frame
        // is read reserves by that frame's Duration as ever; the price is a chain of ours into an exchange of
        // which only a broken PPDU was heard, and it is not measured.
        // SOURCE(esp32s31): HW_WIFIMAC_NO_NAV_BY_THE_TXOP_OF_HE_20261231,
        // HW_WIFIMAC_THE_VENDORS_HAS_NO_NAV_BY_THE_TXOP_OF_HE_20261231.
        // DEPARTURE: IEEE Std 802.11-2024, 26.11.4: while the use of the BSS's color is disabled a station
        // shall send every HE PPDU by the color that its access point names all the same. What the engine
        // sends does. The MAC's own answers to a Trigger carry zero then: they take their color from the
        // MAC's word, whose enable is clear, and the vendor writes the word so. By the owner's word
        // (2026-12-31) the word stays the vendor's: with the enable set the MAC would go on telling PPDUs
        // apart by a color that tells nobody any more whose they are. The price: such an answer goes
        // without a color. The clause has nobody discard an HE SU or MU PPDU for that and names no answer to
        // a Trigger; whether an access point leaves one out is not measured.
        // SOURCE(esp32s31): HW_WIFIMAC_COLOR_OF_AN_ANSWER_TO_A_TRIGGER_20261231.
        he: Width::Mhz20.set(),
    },
    rates: RateSupport {
        dsss_cck: Support::Supported,
        ofdm: Support::Supported,
        ht_max_mcs: HtMcs::new(7),
        // Received and sent, at both widths.
        // SOURCE(esp32s31): HW_WIFIMAC_SHORT_GUARD_AT_20_MHZ_20261118,
        // HW_WIFIMAC_SHORT_GUARD_AT_40_MHZ_20261229.
        ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
        // Received and sent.
        // SOURCE(esp32s31): HW_WIFIMAC_HE_SU_AT_EVERY_MCS_20261230, HW_WIFIMAC_HE_SU_TO_ITS_BOUNDS_20261230.
        he_max_mcs: HeMcs::new(9),
        // Received and sent. SOURCE(esp32s31): HW_WIFIMAC_HE_SU_BY_DUAL_CARRIERS_20261231.
        he_dcm: Support::Supported,
        // Sent whole, and not received: the receiver refuses it by the signal field, and no bit that was tried lets it
        // in. A station says both by one bit (IEEE Std 802.11-2024, Table 9-376, LDPC Coding In Payload), so it
        // neither announces LDPC nor sends by it.
        // SOURCE(esp32s31): HIL_OPEN_HE20_LDPC_MATRIX_2026_07_30, HW_WIFIMAC_HE_ER_SU_LDPC_AND_1X_LTF_20261231,
        // HW_WIFIMAC_REFUSED_BY_THE_SIGNAL_FIELD_20261231, HW_WIFIBB_NO_BIT_LETS_LDPC_IN_20261231.
        he_ldpc: Support::Unsupported,
        spatial_streams: SpatialStreams::ONE,
    },
    ampdu: AmpduCapabilities {
        max_subframes: ChainLength::constant::<64>(),
        formats: PhyFormat::Ht.set().union(PhyFormat::He.set()),
        max_length: &AMPDU_LENGTHS,
    },
    max_mpdu_length: MpduOctets::constant::<LONGEST_MPDU>(),
    // SOURCE(esp32s31): HW_WIFIMAC_SCAN_RULE_WITHOUT_A_BSSID_20261228.
    station_receive_filters: ReceiveRule::BSS_MEMBER.union(ReceiveRule::OtherBssManagement.set()),
    // SOURCE(esp32s31): HW_WIFIMAC_ACCESS_POINT_GETS_PROBE_REQUESTS_20261225.
    access_point_receive_filters: ReceiveRule::BSS_MEMBER
        .union(ReceiveRule::ProbeRequests.set())
        .union(ReceiveRule::Keyless.set()),
    rx_block_ack_max_tid: Tid::constant::<7>(),
    rx_block_ack_max_window: Some(BlockAckWindow::constant::<64>()),
    rx_amsdu_in_ampdu: crate::RX_AMSDU_IN_AMPDU,
    edca_max_aifsn: U8::constant::<15>(),
    edca_max_cw_exponent: U8::constant::<10>(),
    edca_max_txop_limit: TxopLimit::new(u16::MAX),
};

/// The longest MPDU without what the MAC appends: one descriptor holds a frame whole.
const LONGEST_MPDU: usize = MAX_ENCODED_MPDU_LEN - TX_TAIL_BYTES;

/// The set of the image, `K`'s, lies in the port's ([`CAPS`]), or this does not build: the error names
/// the first that does not.
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_contracts_lower_mac::{
///     FormatWidths, Ieee80211Capabilities, LowerMacCapabilities, Width,
/// };
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::capabilities::{CAPS, narrowed};
///
/// /// HE at 40 MHz, which the port does not send.
/// struct Wide;
/// impl Ieee80211Capabilities for Wide {
///     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
///         formats: FormatWidths {
///             he: Width::Mhz40.set(),
///             ..CAPS.formats
///         },
///         ..CAPS
///     };
/// }
/// narrowed::<Wide>();
/// ```
pub const fn narrowed<K: Ieee80211Capabilities>() {
    const {
        if let Some(name) = K::CAPS.beyond(&CAPS) {
            panic!("{}", name);
        }
    }
}
