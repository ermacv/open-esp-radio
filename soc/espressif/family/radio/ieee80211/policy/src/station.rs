//! What a station of ours says of itself: made of what its image's port does and of what its receive
//! side holds, so that it says nothing that either has not. One that would does not build.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, Width};
use oer_protocols_ieee80211_wire::{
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

/// What the Association Request of a station over a port of `K` offers. Its WMM element names no
/// category that delivers by a trigger, for the station asks for its frames by none. The two numbers are
/// [`ht_capabilities`]'.
///
/// The elements of HE are of a step of their own: a port that offers HE has none here.
pub const fn association<K: Ieee80211Capabilities, const BUFFERS: usize, const LONGEST: usize>()
-> AssociationCapabilities {
    const {
        if !K::CAPS.formats.he.is_empty() {
            panic!("a station's HE elements are not here: its port offers no HE");
        }
    }
    AssociationCapabilities {
        ht: ht_capabilities::<K, BUFFERS, LONGEST>(),
        // No request carries it: the negotiation takes no format that the port has not.
        he: [0; 24],
        he_extended: None,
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
