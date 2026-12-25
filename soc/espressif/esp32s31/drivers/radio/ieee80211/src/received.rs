//! What the receive header the MAC writes before a unit says of its frame: whether the
//! port can vouch for it and how long it is ([`frame`]), and the port contract's
//! evidence.

use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{Aggregation, RxEvidence, RxMeta};
use oer_protocols_ieee80211_wire::{channel::Channel, power::Dbm, signal::HtSig};
use oer_soc_espressif_esp32s31_hal::layouts::{
    WifiRxControlPrefix, WifiRxControlTail, wifi_rx_control_prefix::bb_format::BbFormat,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::FRAME_AT;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::FrameBytes;

/// The octets of a receive header without optional ones: the prefix, then the tail.
pub const HEADER: usize = FRAME_AT;
/// A frame's FCS, which the MAC checks and writes to no buffer.
const FCS: usize = 4;
/// The MIC of CCMP-128, the one cipher whose keys the port writes (IEEE Std 802.11-2020, 12.5.3.2).
const MIC: usize = 8;

/// Why the port cannot vouch for a unit, which goes back unread.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unvouched {
    /// The MAC ended its reception with a state that is not success.
    State(u8),
    /// Octets of the channel's estimate or of HE-SIG-B lie between the prefix and the tail.
    /// Nothing of ours asks for them, and no run showed where the frame lies then.
    Optional,
    /// Its lengths do not agree with each other or with what the ring gave.
    Length,
}

/// What became of the frame's MIC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mic {
    /// The MAC opened the frame, checked its MIC and cut it.
    Checked,
    /// The frame is as it was sent: with the MIC it had, if it had one.
    AsSent,
}

/// A frame that the port vouches for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Its octets in the buffer, exactly: without its FCS, and without a MIC that was checked.
    pub octets: Length<{ u16::MAX as usize }>,
    /// What became of its MIC.
    pub mic: Mic,
}

/// The frame behind `header`, of which the ring gave `written` octets: these are a whole number of
/// words, and the frame ends in the last of them.
///
/// SOURCE: `HW_RX_LENGTHS_OF_A_FRAME_20261224`: DUMP_LENGTH is the tail and the frame as it lies in
/// the buffer, SIGNAL_LENGTH the frame as it was sent, its FCS included. The two say whether the
/// MAC cut a MIC.
///
/// # Errors
///
/// Why the port cannot vouch for it.
pub fn frame(header: &[u8; HEADER], written: FrameBytes) -> Result<Frame, Unvouched> {
    let (Some(prefix), Some(tail)) = (
        header.first_chunk::<{ WifiRxControlPrefix::SIZE }>(),
        header.last_chunk::<{ WifiRxControlTail::SIZE }>(),
    ) else {
        return Err(Unvouched::Length);
    };
    let (prefix, tail) = (
        WifiRxControlPrefix::new(prefix),
        WifiRxControlTail::new(tail),
    );
    // Before the tail is read: with optional octets it lies elsewhere.
    if prefix.channel_estimate().length() != 0 || prefix.he_sig_b().present() {
        return Err(Unvouched::Optional);
    }
    for state in [prefix.rxend_state().value(), tail.rx_state().value()] {
        if state != 0 {
            return Err(Unvouched::State(state));
        }
    }
    let lies = usize::from(tail.dump_length().length()).checked_sub(WifiRxControlTail::SIZE);
    let sent = usize::from(tail.signal_length().length()).checked_sub(FCS);
    let (Some(octets), Some(sent)) = (lies, sent) else {
        return Err(Unvouched::Length);
    };
    if octets.checked_next_multiple_of(4) != Some(written.get()) {
        return Err(Unvouched::Length);
    }
    let mic = match sent.checked_sub(octets) {
        Some(0) => Mic::AsSent,
        Some(MIC) => Mic::Checked,
        _ => return Err(Unvouched::Length),
    };
    match Length::new(octets) {
        Ok(octets) => Ok(Frame { octets, mic }),
        Err(_) => Err(Unvouched::Length),
    }
}

/// What the header says of its frame's reception, on `channel`: the RSSI, and how the frame was
/// carried. What of its key is the port's to add; of its rate, its time and the noise it says
/// nothing yet.
#[must_use]
pub fn evidence(header: &[u8; HEADER], channel: Channel) -> RxMeta {
    let nothing = RxMeta::unavailable(channel);
    let Some(prefix) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() else {
        return nothing;
    };
    let rssi = WifiRxControlPrefix::new(prefix).rssi().value();
    RxMeta {
        rssi_dbm: RxEvidence::HardwareObserved(Dbm::new(i8::from_le_bytes([rssi]))),
        aggregation: aggregation(prefix),
        ..nothing
    }
}

/// How the frame behind `header` was carried in its PPDU.
///
/// SOURCE: `WIFI_RX_CONTROL_PREFIX`; seen on the board for OFDM, HT and HE SU
/// (`radio-pair`'s `stream-carried`). VHT, HE MU, HE ER SU and HE TB were not
/// seen, and give no evidence.
#[must_use]
pub const fn aggregation(header: &[u8; WifiRxControlPrefix::SIZE]) -> RxEvidence<Aggregation> {
    let prefix = WifiRxControlPrefix::new(header);
    carried(
        prefix.bb_format().bb_format_variant(),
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
const fn carried(
    format: Option<BbFormat>,
    signal: HtSig,
    members: Members,
) -> RxEvidence<Aggregation> {
    RxEvidence::HardwareObserved(match format {
        Some(BbFormat::DsssCck | BbFormat::Ofdm) => Aggregation::Single,
        Some(BbFormat::Ht) if signal.aggregation() => Aggregation::Ampdu,
        Some(BbFormat::Ht) => Aggregation::Single,
        Some(BbFormat::HeSu) => match members {
            Members::Sole => Aggregation::SMpdu,
            Members::NotSole => Aggregation::Ampdu,
        },
        Some(
            BbFormat::Vht | BbFormat::HeMu | BbFormat::HeErSu | BbFormat::HeTb | BbFormat::VhtMu,
        )
        | None => return RxEvidence::Unavailable,
    })
}

#[cfg(test)]
mod tests;
