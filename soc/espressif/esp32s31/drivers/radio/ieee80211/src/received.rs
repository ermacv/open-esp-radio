//! What the receive header the MAC writes before a unit says of its frame, as
//! the port contract's evidence.

use oer_protocols_ieee80211_contracts_lower_mac::{Aggregation, RxEvidence};
use oer_protocols_ieee80211_wire::signal::HtSig;
use oer_soc_espressif_esp32s31_hal::layouts::{WifiRxControlPrefix, WifiRxControlPrefixBbFormat};

/// How the frame behind `header` was carried in its PPDU.
///
/// SOURCE: `WIFI_RX_CONTROL_PREFIX`; seen on the board for OFDM, HT and HE SU
/// (`radio-pair`'s `stream-carried`). VHT, HE MU, HE ER SU and HE TB were not
/// seen, and give no evidence.
#[must_use]
pub const fn aggregation(header: &[u8; WifiRxControlPrefix::SIZE]) -> RxEvidence<Aggregation> {
    let prefix = WifiRxControlPrefix::new(header);
    carried(
        prefix.bb_format().bb_format(),
        HtSig::from_bytes(prefix.he_siga1().value().to_le_bytes()),
        if prefix.single_mpdu().single_mpdu() {
            Members::Sole
        } else {
            Members::NotSole
        },
    )
}

/// What the MAC says of an A-MPDU's members (`SINGLE_MPDU`).
#[derive(Clone, Copy)]
enum Members {
    Sole,
    NotSole,
}

/// The evidence of a PPDU of `format`: an HT one's HT-SIG, `signal`, says
/// whether it is an aggregate (IEEE Std 802.11-2020, 19.3.9.4.3); every MPDU of
/// an HE one is in an A-MPDU, whose sole one the MAC tells by `members`. Of another
/// format neither means anything.
const fn carried(format: u8, signal: HtSig, members: Members) -> RxEvidence<Aggregation> {
    RxEvidence::HardwareObserved(match format {
        WifiRxControlPrefixBbFormat::BB_FORMAT_DSSS_CCK
        | WifiRxControlPrefixBbFormat::BB_FORMAT_OFDM => Aggregation::Single,
        WifiRxControlPrefixBbFormat::BB_FORMAT_HT if signal.aggregation() => Aggregation::Ampdu,
        WifiRxControlPrefixBbFormat::BB_FORMAT_HT => Aggregation::Single,
        WifiRxControlPrefixBbFormat::BB_FORMAT_HE_SU => match members {
            Members::Sole => Aggregation::SMpdu,
            Members::NotSole => Aggregation::Ampdu,
        },
        _ => return RxEvidence::Unavailable,
    })
}

#[cfg(test)]
mod tests;
