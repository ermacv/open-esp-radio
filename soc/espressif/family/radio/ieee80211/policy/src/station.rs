//! What a station of ours says of itself: made of what its image's port does and of what its receive
//! side holds, so that it says nothing that either has not. One that would does not build.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, Width};
use oer_protocols_ieee80211_wire::{
    he::{
        HeChannelWidthSet, HeLocalCapabilities, HeMacCapabilities, HePhyCapabilities,
        he_capability_ie,
    },
    ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities, MinimumMpduStartSpacing},
    station::AssociationCapabilities,
};

/// The shorter of the two values of the Maximum A-MSDU Length field, which is what a station says that
/// says nothing of it.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.2.
const LONGEST_AMSDU: usize = 3_839;
/// The most that lies around it in a QoS Data frame of three addresses: the MAC header with its QoS and
/// HT Control fields, and CCMP-128's header and MIC (9.2.4, 12.5.2.2).
const AROUND_AMSDU: usize = 26 + 4 + 8 + 8;
/// A QoS Data frame of one packet of an Ethernet: its header, CCMP-128's, LLC and SNAP, the packet, the
/// MIC and the FCS.
const FULL_FRAME: usize = 26 + 8 + 8 + 1_500 + 8 + 4;

/// What a station over a port of `K` says in its HT Capabilities element, whose width follows each request. Its receive side has `BUFFERS` of a frame each, and receives a frame
/// of `LONGEST` octets at the most, over several of them where it has to be: from its MAC header on, with
/// its MIC and without its FCS.
///
/// - Spatial multiplexing power save is disabled: one stream has nothing to save.
/// - The guard interval may be short at the widths at which the port receives it so.
/// - DSSS and CCK go in a 40 MHz network where the port sends them.
/// - An A-MPDU is the longest of the four lengths of the element whose full frames have a buffer each.
/// - **Nothing is asked between two MPDUs of one**, and the request says the larger of that and of what
///   the access point asks for itself. So it is the vendor's word: its station's own value is zero, and
///   an access point that asks for 4 us hears 4 us.
///
/// SOURCE(esp32s31): complete `libnet80211[ieee80211_ht.o]::ieee80211_ht_attach`, which writes the
/// interface's A-MPDU parameters (+0x1b4) of the exponent alone, 0 to 3 by the receive buffers (+0x0e to
/// +0x4a); and `libnet80211[ieee80211_ht.o]::ieee80211_add_htcap_body` +0x5a to +0x88, which says the
/// smaller exponent and the larger spacing of those and of the peer's, which `ieee80211_parse_htcap`
/// (+0x62 to +0x6c) keeps of its element.
///
/// A station whose receive side holds no such A-MSDU does not build:
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_testing_model::ModelCaps;
/// use oer_soc_espressif_family_radio_ieee80211_policy::station::ht_capabilities;
/// const HT: oer_protocols_ieee80211_wire::ht::HtLocalCapabilities =
///     ht_capabilities::<ModelCaps, 56, 3_264>();
/// let _ = HT;
/// ```
///
/// And one of a longer place does:
///
/// ```
/// use oer_protocols_ieee80211_testing_model::ModelCaps;
/// use oer_soc_espressif_family_radio_ieee80211_policy::station::ht_capabilities;
/// const HT: oer_protocols_ieee80211_wire::ht::HtLocalCapabilities =
///     ht_capabilities::<ModelCaps, 56, 4_928>();
/// let _ = HT;
/// ```
pub const fn ht_capabilities<
    K: Ieee80211Capabilities,
    const BUFFERS: usize,
    const LONGEST: usize,
>() -> HtLocalCapabilities {
    const {
        match K::CAPS.rates.ht_max_mcs {
            Some(mcs) if mcs.index() == 7 => {}
            Some(_) | None => panic!("the element says MCS 0 to 7 of one stream"),
        }
        if LONGEST < LONGEST_AMSDU + AROUND_AMSDU {
            panic!("an HT station receives an A-MSDU of 3 839 octets, for it can say no less");
        }
    }
    HtLocalCapabilities::new(
        HtCapabilityInfo::from_bytes([0; 2])
            .with_sm_power_save(HtCapabilityInfo::SM_POWER_SAVE_DISABLED)
            // MEASURE: one spatial stream by STBC, where the build says so.
            .with_stbc_receive(if option_env!("OER_STBC").is_some() {
                U8::constant::<1>()
            } else {
                U8::constant::<0>()
            })
            .with_short_gi20(K::CAPS.rates.ht_short_guard.includes(Width::Mhz20.set()))
            .with_short_gi40(K::CAPS.rates.ht_short_guard.includes(Width::Mhz40.set()))
            .with_dsss_cck_40(K::CAPS.rates.dsss_cck.is_supported()),
        const {
            match longest_ampdu(BUFFERS) {
                Some(longest) => longest,
                None => {
                    panic!("the shortest A-MPDU that a station can announce has a buffer a frame")
                }
            }
        },
    )
}

/// The longest A-MPDU whose full frames have a buffer each of `buffers`, and nothing between two of its MPDUs;
/// none where the shortest has not.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.3: the exponent is 0 to 3, of 8 191 to 65 535 octets.
const fn longest_ampdu(buffers: usize) -> Option<HtAmpduParameters> {
    let mut longest = None;
    let mut exponents: &[U8<2>] = &[
        U8::constant::<0>(),
        U8::constant::<1>(),
        U8::constant::<2>(),
        HtAmpduParameters::EXPONENT_65535_OCTETS,
    ];
    while let [exponent, longer @ ..] = exponents {
        let parameters = HtAmpduParameters::from_bytes([0])
            .with_exponent(*exponent)
            .with_spacing(MinimumMpduStartSpacing::NoRestriction);
        if parameters.max_ampdu_length().get() as usize / FULL_FRAME <= buffers {
            longest = Some(parameters);
        }
        exponents = longer;
    }
    longest
}

/// The HE Capabilities element of a station over a port of `K`: a zero in each field but these.
///
/// - What the port does: its width, one stream of its HE-MCSs both ways, LDPC. HE's dual carrier
///   modulation has two fields of the most constellations, for which the set has no figure: a port that
///   has it does not build.
/// - **An SU beamformee of four space-time streams**, for each station is one, and four are the least
///   (IEEE Std 802.11-2024, 26.7.2 and Table 9-376). Its reports have one column, of one antenna.
/// - 16 us of padding behind a frame and behind a Trigger: a wish for time, and the vendor's own values.
///
/// What the vendor's station says besides is not said, for nobody has shown it of our MAC. All that its
/// element has by default, by the standard's fields (IEEE Std 802.11-2024, 9.4.2.247); a field that is
/// not here is zero there and with us:
///
/// | Field | Bits | The vendor's station | This one |
/// |---|---|---|---|
/// | **HE MAC Capabilities** | | `03 18 9c ca 10 80` | `00 08 00 00 00 00` |
/// | +HTC-HE | 0 | yes | no |
/// | TWT requester | 1 | yes | no |
/// | padding behind a Trigger | 11:10 | 16 us | 16 us |
/// | TIDs of one received aggregate | 14:12 | two | one |
/// | TRS | 18 | yes | no |
/// | BSR | 19 | yes | no |
/// | broadcast TWT | 20 | yes | no |
/// | BlockAck bitmap of 32 bits | 21 | **no** | no |
/// | ack-enabled aggregates | 23 | yes | no |
/// | OM Control | 25 | yes | no |
/// | a longer A-MPDU, the exponent's extension | 28:27 | 1 | 0 |
/// | flexible TWT schedule | 30 | yes | no |
/// | Control frames to several BSSs | 31 | yes | no |
/// | NDP feedback report | 36 | yes | no |
/// | a Trigger in an HT or a VHT PPDU | 47 | yes | no |
/// | **HE PHY Capabilities** | | `00 10 8a 1b 0d c0 1f 00 02 82 01` | `00 00 00 00 0d 00 00 00 00 80 00` |
/// | device class A | 12 | yes | no |
/// | LDPC of the payload | 13 | no | the port's |
/// | an NDP of 4x HE-LTF and 3.2 us | 17 | yes | no |
/// | STBC received | 19 | yes | no |
/// | uplink MU-MIMO in a part of the width | 23 | yes | no |
/// | DCM sent, received | 25:24, 28:27 | 16-QAM both | none |
/// | SU beamformee, its streams | 32, 36:34 | yes, four | yes, four |
/// | reports of Ng 16, SU and MU | 46, 47 | yes | no |
/// | the finer codebooks, SU and MU | 48, 49 | yes | no |
/// | reports by a Trigger: SU, MU, CQI | 50, 51, 52 | yes | no |
/// | 20 MHz in an HE PPDU of 40 MHz | 65 | yes | no |
/// | the CQI without a Trigger | 73 | yes | no |
/// | nominal packet padding | 79:78 | 16 us | 16 us |
/// | more HE-LTFs in a PPDU of several units | 80 | yes | no |
///
/// DCM, STBC, the beamformee and the reports by a Trigger are its configuration's to take back.
///
/// SOURCE(esp32s31): BLOB_LIBNET80211_HE_CAPABILITIES_ANNOUNCED_20261231.
///
/// An HE-MCS that is not the last of a range which the element can name does not build:
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_contracts_lower_mac::{
///     Ieee80211Capabilities, LowerMacCapabilities, RateSupport, Support,
/// };
/// use oer_protocols_ieee80211_testing_model::ModelCaps;
/// use oer_protocols_ieee80211_wire::phy::HeMcs;
/// use oer_soc_espressif_family_radio_ieee80211_policy::station::he_capability;
/// struct Odd;
/// impl Ieee80211Capabilities for Odd {
///     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
///         rates: RateSupport {
///             he_max_mcs: HeMcs::new(8),
///             he_dcm: Support::Unsupported,
///             ..ModelCaps::CAPS.rates
///         },
///         ..ModelCaps::CAPS
///     };
/// }
/// const HE: [u8; 24] = he_capability::<Odd>();
/// let _ = HE;
/// ```
pub const fn he_capability<K: Ieee80211Capabilities>() -> [u8; 24] {
    const {
        let rates = K::CAPS.rates;
        if !K::CAPS.formats.he.is_empty() {
            match rates.he_max_mcs {
                Some(mcs) if matches!(mcs.index(), 7 | 9 | 11) => {}
                Some(_) | None => panic!("the element says HE-MCS 0 to 7, 9 or 11"),
            }
            if K::CAPS.formats.he.includes(Width::Mhz40.set()) {
                panic!("the element says 20 MHz");
            }
            if rates.he_dcm.is_supported() {
                panic!("the element says no constellation of DCM");
            }
        }
    }
    let one_stream = K::CAPS.he_one_stream();
    he_capability_ie(
        HeLocalCapabilities {
            mac: HeMacCapabilities::from_bytes([0; 6])
                .with_trigger_frame_mac_padding(PADDING_16_US),
            phy: HePhyCapabilities::from_bytes([0; 11])
                .with_ldpc_coding_in_payload(K::CAPS.rates.he_ldpc.is_supported())
                .with_su_beamformee(true)
                .with_beamformee_sts_under_80_mhz(FOUR_STREAMS)
                .with_nominal_padding(PADDING_16_US),
            receive: one_stream,
            transmit: one_stream,
        },
        HeChannelWidthSet::MHZ20,
    )
}

/// 16 us, in both fields of a padding.
const PADDING_16_US: U8<2> = U8::constant::<2>();
/// Four space-time streams, less one.
const FOUR_STREAMS: U8<3> = U8::constant::<3>();

/// What the Association Request of a station over a port of `K` offers. Its WMM element names no
/// category that delivers by a trigger, for the station asks for its frames by none. The two numbers are
/// [`ht_capabilities`]'.
///
/// The HE element of a port without HE says that no stream has any HE-MCS, and no request carries it:
/// the negotiation takes no format that the port has not.
pub const fn association<K: Ieee80211Capabilities, const BUFFERS: usize, const LONGEST: usize>()
-> AssociationCapabilities {
    AssociationCapabilities {
        ht: ht_capabilities::<K, BUFFERS, LONGEST>(),
        he: he_capability::<K>(),
        wmm: WMM_INFORMATION,
    }
}

/// The WMM Information element without U-APSD.
///
/// SOURCE: Wi-Fi Multimedia specification 1.2, 2.2.1: the Microsoft OUI, type 2, subtype 0, version 1,
/// and the QoS Info field of a station that delivers by no trigger, zero.
const WMM_INFORMATION: [u8; 9] = [221, 7, 0x00, 0x50, 0xf2, 2, 0, 1, 0];

#[cfg(test)]
mod tests;
