//! What the receive header the MAC writes before a unit says of its frame: whether the
//! port can vouch for it and how long it is ([`frame`]), and the port contract's
//! evidence.

use oer_ip_espressif_modem_pwr_block::MacTime;
use oer_ip_espressif_wifi_mac_block::receive::FRAME_AT;
use oer_ip_espressif_wifi_mac_block::{CCMP_MIC_BYTES, FCS_BYTES, MacLegacyRate};
use oer_ip_espressif_wifi_mac_receive_order::FrameBytes;
use oer_portable_values_bounded::{Length, bits::U32};
use oer_portable_values_counter::Reading;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Aggregation, LinkMetric, RxCryptoStatus, RxEvidence, RxMeta, RxMetadata, SignalMetadata,
};
use oer_protocols_ieee80211_wire::{
    channel::Channel,
    phy::PhyRate,
    signal::{HeSuSigA1, HeSuSigA2, HtSig},
};
use oer_soc_espressif_esp32s31_root::layouts::{
    WifiRxControlPrefix, WifiRxControlTail, wifi_rx_control_prefix::bb_format::BbFormat,
};

use crate::transmit::program::of_legacy;

/// The octets of a receive header, the prefix and then the tail: where each frame begins.
///
/// The MAC writes two more things between the prefix and the tail, each by a switch of its own, and
/// both are off: HE-SIG-B by bit 0 of `0x2010_410c` (`DUMP_COMPLETE_HESIGB`), which the MAC's start
/// clears, and the channel's estimate by bit 23 of `0x2010_4098` (`CSI_APPEND_ENABLE`), which nothing
/// sets. The prefix has a length of the estimate, which says nothing while its switch is off. Who
/// turns either on makes the frame's place be read from the header.
///
/// SOURCE(esp32s31): complete `libpp[wdev.o]::get_sublen_offset`
/// (`BLOB_LIBPP_RX_FRAME_PLACE_20261230`).
pub const HEADER: usize = FRAME_AT;
/// The octets of a long place that holds the longest unit an HT station has to receive, an A-MSDU of
/// 3 839 octets, with its header: three buffers of 1 664.
pub const LONG_PLACE: usize = 4_992;

/// The longest frame of a unit in a long place of `place` octets: what is behind its receive header.
pub const fn longest_in(place: usize) -> usize {
    place.saturating_sub(HEADER)
}

/// Why the port cannot vouch for a unit, which goes back unread.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unvouched {
    /// The MAC ended its reception with a state that is not success.
    State(u8),
    /// HE-SIG-B lies between the prefix and the tail, which nothing of ours asks for.
    HeSigB,
    /// Its lengths do not agree with each other or with what the ring gave.
    Length,
}

/// The state of a protected frame whose key the MAC lacks, which comes to an interface whose rule asks for
/// these: of it the buffer has the first octets alone. No damaged frame was seen in it.
///
/// SOURCE: `HW_WIFIMAC_ERROR_DUMP_OF_A_STRANGER_20261224`, `HW_WIFIMAC_STATE_OF_A_FRAME_WITHOUT_A_KEY_20270101`.
pub const KEYLESS: u8 = 0xe4;
/// How many octets of such a frame the MAC writes: its header and four of CCMP's.
pub const KEYLESS_OCTETS: Length<{ u16::MAX as usize }> = Length::constant::<28>();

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
    // Before the tail is read: with HE-SIG-B it lies elsewhere.
    if prefix.he_sig_b().present() {
        return Err(Unvouched::HeSigB);
    }
    for state in [prefix.rxend_state().value(), tail.rx_state().value()] {
        if state != 0 {
            return Err(Unvouched::State(state));
        }
    }
    let lies = usize::from(tail.dump_length().length()).checked_sub(WifiRxControlTail::SIZE);
    let sent = usize::from(tail.signal_length().length()).checked_sub(FCS_BYTES);
    let (Some(octets), Some(sent)) = (lies, sent) else {
        return Err(Unvouched::Length);
    };
    if octets.checked_next_multiple_of(4) != Some(written.get()) {
        return Err(Unvouched::Length);
    }
    let mic = match sent.checked_sub(octets) {
        Some(0) => Mic::AsSent,
        // CCMP-128's is the one cipher whose keys the port writes.
        Some(CCMP_MIC_BYTES) => Mic::Checked,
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
    /// rate, and how it was carried, with what the port says of its key, `crypto`. Its time is the port's
    /// alone ([`Self::began`]).
    #[must_use]
    pub fn meta(
        &self,
        channel: Channel,
        noise: Dbm,
        crypto: RxEvidence<RxCryptoStatus>,
    ) -> UnitMeta {
        let rssi = WifiRxControlPrefix::new(self.prefix).rssi().value();
        let rssi = Dbm::new(rssi.cast_signed());
        told(self.prefix);
        UnitMeta {
            common: RxMeta {
                rssi_dbm: RxEvidence::HardwareObserved(rssi),
                noise_floor_dbm: RxEvidence::HardwareObserved(noise),
                rate: rate(self.prefix),
                aggregation: aggregation(self.prefix),
                crypto,
                ..RxMeta::unavailable(channel)
            },
            metric: LinkMetric::new(rssi, noise),
        }
    }
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: of each format, the units, and HE-SIG-A1 and -A2 of the last.
    pub static TOLD: [[core::sync::atomic::AtomicU32; 3]; 8] = zeroed in critical_bss "told";
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: the receiver's block as it was kept.
    pub static KEPT: [core::sync::atomic::AtomicU32; 256] = zeroed in critical_bss "kept";
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: its bits that change by themselves.
    pub static RESTLESS: [core::sync::atomic::AtomicU32; 256] = zeroed in critical_bss "restless";
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: the header of the last unit, by words, and behind it the nine words of the baseband that change by
    /// themselves, read as the unit was taken.
    pub static LAST: [core::sync::atomic::AtomicU32; 23] = zeroed in critical_bss "last";
}

/// MEASURE: the nine.
pub const NINE: [usize; 9] = [
    0x2010_8038,
    0x2010_7888,
    0x2010_803c,
    0x2010_8044,
    0x2010_8048,
    0x2010_7078,
    0x2010_78c0,
    0x2010_7138,
    0x2010_740c,
];

fn told(header: &[u8; WifiRxControlPrefix::SIZE]) {
    use core::sync::atomic::Ordering::SeqCst;
    #[cfg(target_arch = "riscv32")]
    {
        let words = header
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word));
        let nine = NINE
            .iter()
            .map(|at| oer_portable_machine_mmio::measured_word(*at));
        for (place, word) in LAST.iter().zip(words.chain(nine)) {
            place.store(word, SeqCst);
        }
    }
    let prefix = WifiRxControlPrefix::new(header);
    let at = match prefix.bb_format().bb_format_variant() {
        Some(BbFormat::DsssCck) => 0,
        Some(BbFormat::Ofdm) => 1,
        Some(BbFormat::Ht) => 2,
        Some(BbFormat::Vht | BbFormat::VhtMu) => 3,
        Some(BbFormat::HeSu) => 4,
        Some(BbFormat::HeMu) => 5,
        Some(BbFormat::HeErSu) => 6,
        Some(BbFormat::HeTb) | None => 7,
    };
    if let Some([count, first, second]) = TOLD.get(at) {
        count.fetch_add(1, SeqCst);
        first.store(prefix.he_siga1().value(), SeqCst);
        second.store(prefix.he_siga2().value().into(), SeqCst);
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
/// (`radio-pair`'s `stream-carried`). VHT, HE MU and HE TB were not
/// seen. HE ER SU was, alone in its PPDU, and its members were not looked at
/// (`HW_WIFIMAC_HE_ER_SU_LDPC_AND_1X_LTF_20261231`). None of them gives evidence.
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
