//! What the receive header the MAC writes before a unit says of its frame: whether the
//! port can vouch for it and how long it is ([`frame`]), and the port contract's
//! evidence.

use oer_ip_espressif_modem_pwr_block::MacTime;
use oer_ip_espressif_wifi_mac_block::MacLegacyRate;
use oer_ip_espressif_wifi_mac_block::receive::FRAME_AT;
use oer_ip_espressif_wifi_mac_receive_order::FrameBytes;
use oer_portable_values_bounded::{Length, bits::U32};
use oer_portable_values_counter::Reading;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Aggregation, LinkMetric, RxCryptoStatus, RxEvidence, RxMeta, RxMetadata, SignalMetadata,
};
use oer_protocols_ieee80211_wire::{
    channel::Channel,
    phy::PhyRate,
    power::Dbm,
    signal::{HeSuSigA1, HeSuSigA2, HtSig},
};
use oer_soc_espressif_esp32s31_hal::layouts::{
    WifiRxControlPrefix, WifiRxControlTail, wifi_rx_control_prefix::bb_format::BbFormat,
};

use crate::transmit::program::of_legacy;

/// The octets of a receive header without optional ones: the prefix, then the tail.
pub const HEADER: usize = FRAME_AT;
/// The octets of a long place that holds the longest unit an HT station has to receive, an A-MSDU of
/// 3 839 octets, with its header: three buffers of 1 664.
pub const LONG_PLACE: usize = 4_992;

/// The longest frame of a unit in a long place of `place` octets: what is behind its receive header.
pub const fn longest_in(place: usize) -> usize {
    place.saturating_sub(HEADER)
}

/// A frame's FCS, which the MAC checks and writes to no buffer.
const FCS: usize = 4;
/// The MIC of CCMP-128, the one cipher whose keys the port writes (IEEE Std 802.11-2024, 12.5.2.2).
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

/// A frame that the port vouches for, and the header that says so.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame<'h> {
    /// Its octets in the buffer, exactly: without its FCS, and without a MIC that was checked.
    pub octets: Length<{ u16::MAX as usize }>,
    /// What became of its MIC.
    pub mic: Mic,
    /// The header's prefix.
    prefix: &'h [u8; WifiRxControlPrefix::SIZE],
}

// MEASURE: units short, long, other; the level's sum, weakest and strongest as -dBm; then the MAC's words: ends,
// checksums, signal fields, aborts, no buffer, overflow.
oer_soc_espressif_family_contracts_layout::uncached_static! {
    pub static HEARD: [core::sync::atomic::AtomicU32; 12] = [const { core::sync::atomic::AtomicU32::new(0) }; 12], shared, in "measure_heard";
}

fn heard(rate: RxEvidence<PhyRate>, rssi: Dbm) {
    use core::sync::atomic::Ordering::Relaxed;
    let [short, long, other, sum, weakest, strongest, ..] = &*HEARD.shared();
    match rate {
        RxEvidence::HardwareObserved(PhyRate::Ht(rate)) if rate.short_gi() => short,
        RxEvidence::HardwareObserved(PhyRate::Ht(_)) => long,
        _ => {
            other.fetch_add(1, Relaxed);
            return;
        }
    }
    .fetch_add(1, Relaxed);
    let level = u32::from(rssi.get().unsigned_abs());
    sum.fetch_add(level, Relaxed);
    weakest.fetch_max(level, Relaxed);
    if level < strongest.load(Relaxed) || strongest.load(Relaxed) == 0 {
        strongest.store(level, Relaxed);
    }
}

/// The metadata of a unit: what its header says, and its signal over the noise. The MAC writes an
/// RSSI for each frame that the port vouches for, and the noise floor stands in a word of the
/// baseband, so every unit has both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitMeta {
    common: RxMeta,
    metric: LinkMetric,
}

impl UnitMeta {
    /// Of a place that never had a unit: nobody reads it.
    pub(crate) const fn vacant(channel: Channel) -> Self {
        let nothing = Dbm::new(0);
        Self {
            common: RxMeta::unavailable(channel),
            metric: LinkMetric::new(nothing, nothing),
        }
    }

    /// The same with what the port says of the frame's key.
    #[must_use]
    pub fn with_crypto(self, crypto: RxEvidence<RxCryptoStatus>) -> Self {
        Self {
            common: RxMeta {
                crypto,
                ..self.common
            },
            ..self
        }
    }
}

impl RxMetadata for UnitMeta {
    fn common(&self) -> &RxMeta {
        &self.common
    }
}

impl SignalMetadata for UnitMeta {
    fn link_metric(&self) -> LinkMetric {
        self.metric
    }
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
pub fn frame(header: &[u8; HEADER], written: FrameBytes) -> Result<Frame<'_>, Unvouched> {
    let (Some(head), Some(tail)) = (
        header.first_chunk::<{ WifiRxControlPrefix::SIZE }>(),
        header.last_chunk::<{ WifiRxControlTail::SIZE }>(),
    ) else {
        return Err(Unvouched::Length);
    };
    let (prefix, tail) = (WifiRxControlPrefix::new(head), WifiRxControlTail::new(tail));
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
        Ok(octets) => Ok(Frame {
            octets,
            mic,
            prefix: head,
        }),
        Err(_) => Err(Unvouched::Length),
    }
}

impl Frame<'_> {
    /// When its PPDU began, by the MAC's own time. An 802.11b frame has no time of its own: this is
    /// the start of the last PPDU of another format, which is earlier.
    ///
    /// SOURCE: `HW_WIFIMAC_RX_TIME_IS_A_PPDU_S_START_20261225`.
    #[must_use]
    pub fn began(&self) -> Reading<MacTime> {
        Reading::new(WifiRxControlPrefix::new(self.prefix).timestamp().value())
    }

    /// What its header says of its reception on `channel`, over a floor of `noise`: the RSSI, the
    /// rate, and how it was carried. What of its key is the port's to add ([`UnitMeta::with_crypto`]);
    /// its time is the port's alone ([`Self::began`]).
    #[must_use]
    pub fn meta(&self, channel: Channel, noise: Dbm) -> UnitMeta {
        let rssi = WifiRxControlPrefix::new(self.prefix).rssi().value();
        let rssi = Dbm::new(rssi.cast_signed());
        heard(rate(self.prefix), rssi);
        UnitMeta {
            common: RxMeta {
                rssi_dbm: RxEvidence::HardwareObserved(rssi),
                noise_floor_dbm: RxEvidence::HardwareObserved(noise),
                rate: rate(self.prefix),
                aggregation: aggregation(self.prefix),
                ..RxMeta::unavailable(channel)
            },
            metric: LinkMetric::new(rssi, noise),
        }
    }
}

/// The rate of the PPDU that the frame behind `header` came in: a non-HT one's by its code, an HT and
/// an HE SU one's by its own SIG fields, which the header has as they came. Of another format, and of
/// fields that name no rate of ours, there is no evidence.
///
/// SOURCE: `WIFI_RX_CONTROL_PREFIX`, `HW_WIFIMAC_RX_RATE_CODES_20261225`.
const fn rate(header: &[u8; WifiRxControlPrefix::SIZE]) -> RxEvidence<PhyRate> {
    let prefix = WifiRxControlPrefix::new(header);
    let (first, second) = (
        prefix.he_siga1().value().to_le_bytes(),
        prefix.he_siga2().value().to_le_bytes(),
    );
    let rate = match prefix.bb_format().bb_format_variant() {
        Some(BbFormat::DsssCck | BbFormat::Ofdm) => {
            let code = U32::<5>::field::<0>(prefix.rate().rate() as u32);
            match MacLegacyRate::from_code(code) {
                Some(rate) => Some(PhyRate::Legacy(of_legacy(rate))),
                None => None,
            }
        }
        Some(BbFormat::Ht) => match HtSig::from_bytes(first).rate() {
            Some(rate) => Some(PhyRate::Ht(rate)),
            None => None,
        },
        Some(BbFormat::HeSu) => {
            match HeSuSigA1::from_bytes(first).rate(HeSuSigA2::from_bytes(second)) {
                Some(rate) => Some(PhyRate::He(rate)),
                None => None,
            }
        }
        Some(
            BbFormat::Vht | BbFormat::HeMu | BbFormat::HeErSu | BbFormat::HeTb | BbFormat::VhtMu,
        )
        | None => None,
    };
    match rate {
        Some(rate) => RxEvidence::HardwareObserved(rate),
        None => RxEvidence::Unavailable,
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
/// whether it is an aggregate (IEEE Std 802.11-2024, 19.3.9.4.3); every MPDU of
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
pub(crate) mod tests;
