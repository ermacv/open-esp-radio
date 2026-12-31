//! Shared, allocation-free IEEE 802.11n HT information elements.
//!
//! These records encode caller-selected one-spatial-stream HT capabilities
//! shared by the radio roles. The validated channel geometry decides whether a BSS
//! advertises HT20 or HT40; callers cannot independently select contradictory
//! capability and operation elements.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::channel::{Band, Channel, ChannelWidth};
use crate::coexistence::HtWidth;
use crate::element::ElementId;
use crate::phy::HtMcs;
use crate::protection::HtOperationProtection;
use oer_portable_values_bounded::bits::U8;

pub const HT_CAPABILITY_IE_LEN: usize = 28;
pub const HT_OPERATION_IE_LEN: usize = 24;

/// The standard HT Duplicate modulation-and-coding selector, MCS32.
///
/// MCS32 is a special single-stream 40-MHz duplicate mode. It is not the next
/// member of the ordinary one-spatial-stream MCS0..MCS7 range, so keeping it
/// as a zero-sized marker prevents rate-selection code from ordering it as a
/// faster spatial-stream rate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HtDuplicateMcs32;

impl HtDuplicateMcs32 {
    pub const CAPABILITY_IE_BYTE: usize = 9;
    pub const CAPABILITY_IE_MASK: u8 = HtMcs32Octet::from_bytes([0])
        .with_supported(true)
        .to_bytes()[0];

    pub const fn new() -> Self {
        Self
    }

    pub const fn supports_width(width: ChannelWidth) -> bool {
        matches!(width, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below)
    }

    /// Advertise receive-only MCS32 in a complete HT Capabilities IE.
    ///
    /// TX MCS Parameters bit one marks the TX and RX sets as unequal. Without
    /// it, setting the RX MCS32 bit would also claim unimplemented TX support.
    pub const fn advertise_receive_only(self, element: &mut [u8; HT_CAPABILITY_IE_LEN]) {
        element[Self::CAPABILITY_IE_BYTE] =
            HtMcs32Octet::from_bytes([element[Self::CAPABILITY_IE_BYTE]])
                .with_supported(true)
                .to_bytes()[0];
        element[17] = HtTxMcs::from_bytes([element[17]])
            .with_defined(true)
            .with_unequal(true)
            .to_bytes()[0];
    }
}

/// Caller-selected local HT advertisement, independent of peer observations.
///
/// The encoder writes the channel-width bit of the capability base by the validated BSS channel, and
/// leaves the short guard interval of 40 MHz out of a 20 MHz one. The caller supplies its
/// reviewed A-MPDU receive limits; the MCSs are those of one stream, 0 to 7, in both directions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HtLocalCapabilities {
    capability_info: HtCapabilityInfo,
    ampdu_parameters: HtAmpduParameters,
}

impl HtLocalCapabilities {
    pub const fn new(
        capability_info: HtCapabilityInfo,
        ampdu_parameters: HtAmpduParameters,
    ) -> Self {
        Self {
            capability_info,
            ampdu_parameters,
        }
    }
}

/// The first octet of the receive MCS bitmap: MCS 0 to 7, all of one stream.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.4 (Supported MCS Set field).
const ONE_STREAM_MCS: u8 = 0xff;

/// Build the complete one-stream HT Capabilities element for one BSS.
pub const fn ht_capability_ie(
    local_ht: HtLocalCapabilities,
    channel: Channel,
) -> [u8; HT_CAPABILITY_IE_LEN] {
    ht_capability_ie_for_peer(local_ht, channel, None)
}

/// [`ht_capability_element`] of a BSS on `channel`.
pub const fn ht_capability_ie_for_peer(
    local_ht: HtLocalCapabilities,
    channel: Channel,
    peer: Option<HtPeerCapabilities>,
) -> [u8; HT_CAPABILITY_IE_LEN] {
    let width = match channel.width() {
        ChannelWidth::Mhz20 => HtWidth::Mhz20,
        ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below => HtWidth::Mhz40,
    };
    ht_capability_element(local_ht, channel.band(), width, peer)
}

/// Build the HT Capabilities element advertised to one known peer, in `band` and with `width`.
///
/// Complete vendor `ieee80211_add_htcap_body` negotiates the receive A-MPDU
/// parameters in an association response: it selects the smaller maximum
/// A-MPDU exponent and the larger minimum MPDU spacing, and so does a station's request, by what
/// its access point said. Beacons have no peer record and therefore retain the local interface value.
pub const fn ht_capability_element(
    local_ht: HtLocalCapabilities,
    band: Band,
    width: HtWidth,
    peer: Option<HtPeerCapabilities>,
) -> [u8; HT_CAPABILITY_IE_LEN] {
    // The width owns its own bit even when the caller supplies it in the capability base. The two
    // bits of 40 MHz beside others are of the 2.4 GHz band alone (IEEE Std 802.11-2024, 11.15.8,
    // 11.15.11).
    let ghz2_4 = matches!(band, Band::Ghz2_4);
    let base = local_ht.capability_info;
    let width40 = matches!(width, HtWidth::Mhz40);
    let [c0, c1] = base
        .with_dsss_cck_40(base.dsss_cck_40() && ghz2_4)
        .with_forty_mhz_intolerant(base.forty_mhz_intolerant() && ghz2_4)
        .with_width40(width40)
        .with_short_gi40(base.short_gi40() && width40)
        .to_bytes();
    let mut element = [0_u8; HT_CAPABILITY_IE_LEN];
    element[0] = ElementId::HT_CAPABILITIES.value();
    element[1] = crate::encoding::octet::<{ HT_CAPABILITY_IE_LEN - 2 }>();
    element[2] = c0;
    element[3] = c1;
    let local = local_ht.ampdu_parameters;
    let [ampdu_parameters] = match peer {
        Some(peer) => {
            let peer = peer.ampdu_parameters;
            let exponent = if local.exponent().get() < peer.exponent().get() {
                local.exponent()
            } else {
                peer.exponent()
            };
            let spacing = if local.spacing().encoding().get() > peer.spacing().encoding().get() {
                local.spacing()
            } else {
                peer.spacing()
            };
            HtAmpduParameters::from_bytes([0])
                .with_exponent(exponent)
                .with_spacing(spacing)
        }
        None => local,
    }
    .to_bytes();
    element[4] = ampdu_parameters;
    element[5] = ONE_STREAM_MCS;
    let [tx_mcs] = HtTxMcs::from_bytes([0]).with_defined(true).to_bytes();
    element[17] = tx_mcs;
    element
}

/// Build the complete HT Operation element for one validated BSS channel and
/// its current protection requirements.
pub const fn ht_operation_ie(
    channel: Channel,
    protection: HtOperationProtection,
) -> [u8; HT_OPERATION_IE_LEN] {
    let mut element = [0_u8; 24];
    element[0] = ElementId::HT_OPERATION.value();
    element[1] = crate::encoding::octet::<{ HT_OPERATION_IE_LEN - 2 }>();
    element[2] = channel.number();
    let [width] = HtOperationInfo::of(channel.width()).to_bytes();
    element[3] = width;
    let [protection] = protection.information().to_bytes();
    element[4] = protection;
    element
}

/// The Basic HT-MCS Set of a BSS: the MCSs that each of its HT stations receives and sends.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.55 (HT Operation element: a bitmap of MCS 0 to 76, the rest
/// reserved).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BasicHtMcsSet([u8; 10]);

impl BasicHtMcsSet {
    /// Of a complete HT Operation element.
    pub(crate) const fn of(operation: &[u8; HT_OPERATION_IE_LEN]) -> Self {
        let [_, _, _, _, _, _, _, _, a, b, c, d, e, f, g, h, i, j, ..] = *operation;
        Self([a, b, c, d, e, f, g, h, i, j & 0x1f])
    }

    /// Whether a station that has the MCSs that `has` says, and none above [`HtMcs`]'s, may be an
    /// HT station of the BSS (6.5.4.2.4).
    pub fn is_within(self, has: impl Fn(HtMcs) -> bool) -> bool {
        (0..).zip(self.0).all(|(octet, bits): (u8, u8)| {
            (0..8_u8).all(|bit| {
                bits & 1_u8.wrapping_shl(u32::from(bit)) == 0
                    || HtMcs::new(octet.saturating_mul(8).saturating_add(bit)).is_some_and(&has)
            })
        })
    }
}

/// One peer's directly observed one-stream HT receive capabilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HtPeerCapabilities {
    capability_info: HtCapabilityInfo,
    ampdu_parameters: HtAmpduParameters,
    rx_ht_duplicate_mcs32: bool,
}

impl HtPeerCapabilities {
    pub const fn supports_40_mhz(self) -> bool {
        self.capability_info.width40()
    }

    /// HT Capabilities Information HT-Greenfield.
    pub const fn supports_greenfield(self) -> bool {
        self.capability_info.greenfield()
    }

    pub const fn supports_short_guard_interval(self, width: ChannelWidth) -> bool {
        match width {
            ChannelWidth::Mhz20 => self.capability_info.short_gi20(),
            ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below => {
                self.supports_40_mhz() && self.capability_info.short_gi40()
            }
        }
    }

    /// Whether an access point lets its stations send DSSS and CCK in a 40 MHz BSS.
    pub const fn allows_dsss_cck_in_40_mhz(self) -> bool {
        self.capability_info.dsss_cck_40()
    }

    pub const fn ampdu_parameters(self) -> HtAmpduParameters {
        self.ampdu_parameters
    }

    /// Whether the peer can receive the special 40-MHz HT Duplicate mode.
    ///
    /// A malformed peer which sets MCS32 without also admitting 40 MHz is
    /// rejected here even though its raw Supported MCS Set bit is retained by
    /// the parser.
    pub const fn supports_ht_duplicate_mcs32(self) -> bool {
        self.rx_ht_duplicate_mcs32 && self.supports_40_mhz()
    }

    pub const fn ht_duplicate_mcs32(self) -> Option<HtDuplicateMcs32> {
        if self.supports_ht_duplicate_mcs32() {
            Some(HtDuplicateMcs32::new())
        } else {
            None
        }
    }
}

/// Parse a complete information-element stream into one-stream HT facts.
pub fn ht_peer_capabilities(bytes: &[u8]) -> Option<HtPeerCapabilities> {
    let mut remaining = oer_portable_values_wire::Reader::new(bytes);
    while let [_, length, ..] = *remaining.remaining() {
        let record = remaining.take(usize::from(length).checked_add(2)?).ok()?;
        if let Ok(record) = <&[u8; HT_CAPABILITY_IE_LEN]>::try_from(record)
            && let [id, _, c0, c1, ampdu_parameters, rx_mcs_0_to_7, ..] = *record
            && ElementId::new(id) == ElementId::HT_CAPABILITIES
            // It receives a one-stream MCS at least.
            && rx_mcs_0_to_7 != 0
        {
            return Some(HtPeerCapabilities {
                capability_info: HtCapabilityInfo::from_bytes([c0, c1]),
                ampdu_parameters: HtAmpduParameters::from_bytes([ampdu_parameters]),
                rx_ht_duplicate_mcs32: HtMcs32Octet::from_bytes([
                    record[HtDuplicateMcs32::CAPABILITY_IE_BYTE]
                ])
                .supported(),
            });
        }
    }
    None
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.2 (HT Capabilities Info field).
    pub struct HtCapabilityInfo[2] (little) {
        pub width40, with_width40: bool = 1..2;
        pub sm_power_save, with_sm_power_save: (u8) = 2..4;
        pub greenfield, with_greenfield: bool = 4..5;
        pub short_gi20, with_short_gi20: bool = 5..6;
        pub short_gi40, with_short_gi40: bool = 6..7;
        /// Rx STBC: of so many spatial streams, 1 to 3; 0, none.
        pub stbc_receive, with_stbc_receive: (u8) = 8..10;
        /// DSSS/CCK Mode in 40 MHz: an access point's allows its stations DSSS and CCK in a 40 MHz
        /// BSS (IEEE Std 802.11-2024, 11.15.8).
        pub dsss_cck_40, with_dsss_cck_40: bool = 12..13;
        /// Forty MHz Intolerant: no 40 MHz BSS is to be around the sender (11.15.11).
        pub forty_mhz_intolerant, with_forty_mhz_intolerant: bool = 14..15;
    }
}
impl HtCapabilityInfo {
    /// The SM Power Save value of a station that keeps all its receive
    /// chains on: SM power save disabled.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.2 (HT Capabilities Info field,
    /// SM Power Save subfield: 0 static, 1 dynamic, 3 disabled).
    pub const SM_POWER_SAVE_DISABLED: U8<2> = U8::constant::<3>();
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.3 (A-MPDU Parameters field).
    pub struct HtAmpduParameters[1] (little) {
        pub exponent, with_exponent: (u8) = 0..2;
        pub spacing, with_spacing: (MinimumMpduStartSpacing) = 2..5;
    }
}
impl HtAmpduParameters {
    /// The Maximum A-MPDU Length Exponent of the longest A-MPDU, 65 535
    /// octets.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.3 (A-MPDU Parameters field).
    pub const EXPONENT_65535_OCTETS: U8<2> = U8::constant::<3>();

    /// The Maximum A-MPDU Length the exponent names: `2^(13 + exponent) - 1`
    /// octets.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.3 (A-MPDU Parameters field).
    pub const fn max_ampdu_length(self) -> crate::ampdu::PsduOctets {
        crate::ampdu::PsduOctets::new(match self.exponent().get() {
            0 => (1 << 13) - 1,
            1 => (1 << 14) - 1,
            2 => (1 << 15) - 1,
            _ => (1 << 16) - 1,
        })
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.55 (HT Operation element).
    pub struct HtOperationInfo[1] (little) {
        secondary, with_secondary: (u8) = 0..2;
        width40, with_width40: bool = 2..3;
    }
}

impl HtOperationInfo {
    /// Of a BSS so wide: 40 MHz names its second channel, and lets its stations send on both.
    pub const fn of(width: ChannelWidth) -> Self {
        Self::from_bytes([0])
            .with_secondary(match width {
                ChannelWidth::Mhz20 => U8::ZERO,
                ChannelWidth::Mhz40Above => U8::constant::<1>(),
                ChannelWidth::Mhz40Below => U8::constant::<3>(),
            })
            .with_width40(!matches!(width, ChannelWidth::Mhz20))
    }

    /// How wide the BSS is: 40 MHz where it names its second channel and lets its stations send on
    /// both (IEEE Std 802.11-2024, 11.15.4.2).
    pub const fn width(self) -> ChannelWidth {
        match (self.width40(), self.secondary().get()) {
            (true, 1) => ChannelWidth::Mhz40Above,
            (true, 3) => ChannelWidth::Mhz40Below,
            _ => ChannelWidth::Mhz20,
        }
    }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.4 (Supported MCS Set field).
    pub struct HtTxMcs[1] (little) {
        pub defined, with_defined: bool = 0..1;
        pub unequal, with_unequal: bool = 1..2;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.4 (Supported MCS Set, RX MCS bitmap octet 4).
    pub struct HtMcs32Octet[1] (little) {
        pub supported, with_supported: bool = 0..1;
    }
}

#[cfg(test)]
mod tests;

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.54.3 (Minimum MPDU Start Spacing code).
    pub struct HtAmpduSpacingCode[1] (little) {
        pub spacing, with_spacing: (MinimumMpduStartSpacing) = 0..3;
    }
}

oer_portable_values_wire::bitfield! {
    /// The Minimum MPDU Start Spacing subfield: the shortest time between
    /// the starts of two MPDUs of an A-MPDU (IEEE Std 802.11-2024,
    /// 9.4.2.54.3).
    pub enum MinimumMpduStartSpacing: u8 [3] {
        NoRestriction = 0,
        Us0_25 = 1,
        Us0_5 = 2,
        Us1 = 3,
        Us2 = 4,
        Us4 = 5,
        Us8 = 6,
        Us16 = 7,
    }
}

/// A time in quarters of a microsecond, the least Minimum MPDU Start Spacing: with it the octets
/// that a rate sends in one are counted in a `u32`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct QuarterMicroseconds(u32);

impl QuarterMicroseconds {
    /// Their number, 64 at most.
    pub(crate) const fn count(self) -> u32 {
        self.0
    }
}

impl MinimumMpduStartSpacing {
    /// The time.
    pub(crate) const fn time(self) -> QuarterMicroseconds {
        QuarterMicroseconds(match self {
            Self::NoRestriction => 0,
            Self::Us0_25 => 1,
            Self::Us0_5 => 2,
            Self::Us1 => 4,
            Self::Us2 => 8,
            Self::Us4 => 16,
            Self::Us8 => 32,
            Self::Us16 => 64,
        })
    }
}
