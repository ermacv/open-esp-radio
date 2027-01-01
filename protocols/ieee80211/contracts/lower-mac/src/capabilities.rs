//! What a lower-MAC backend supports.

use oer_protocols_ieee80211_wire::he::HeMcsNssSupport;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::{
    ampdu::SubframeDistance,
    channel::{Band, Channel, ChannelWidth},
    he::HeChannelWidthSet,
    ht::MinimumMpduStartSpacing,
    phy::{
        Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, PhyRate,
        PpduBandwidth, SpatialStreams,
    },
};

use crate::control::{ReceiveFilter, VifRole};
use crate::extensions::AmpduCapabilities;
use oer_portable_values_bounded::bits::U8;
use oer_portable_values_bounded::{Length, Set};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;

oer_portable_values_bounded::members! {
    /// A channel width without its geometry: the side of a 40 MHz channel's
    /// secondary is the access point's.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
    pub enum Width {
        /// 20 MHz.
        Mhz20,
        /// 40 MHz.
        Mhz40,
    }
}

impl Width {
    /// The width of `width`, its geometry left out.
    pub const fn of(width: ChannelWidth) -> Self {
        match width {
            ChannelWidth::Mhz20 => Self::Mhz20,
            ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below => Self::Mhz40,
        }
    }

    /// The width of a PPDU of `bandwidth`, when a width names it: 20 and
    /// 40 MHz do.
    #[optimize(speed)] pub const fn of_bandwidth(bandwidth: PpduBandwidth) -> Option<Self> {
        match bandwidth {
            PpduBandwidth::Mhz20 => Some(Self::Mhz20),
            PpduBandwidth::Mhz40 => Some(Self::Mhz40),
            PpduBandwidth::Mhz80 | PpduBandwidth::Mhz160 => None,
        }
    }

    /// A PPDU's bandwidth of this width.
    pub const fn bandwidth(self) -> PpduBandwidth {
        match self {
            Self::Mhz20 => PpduBandwidth::Mhz20,
            Self::Mhz40 => PpduBandwidth::Mhz40,
        }
    }

    /// The width in MHz.
    pub const fn mhz(self) -> u16 {
        match self {
            Self::Mhz20 => 20,
            Self::Mhz40 => 40,
        }
    }
}

oer_portable_values_bounded::members! {
    /// A PPDU format.
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum PhyFormat {
        /// Non-HT: DSSS, CCK and OFDM.
        NonHt,
        /// High throughput.
        Ht,
        /// High efficiency.
        He,
    }
}

impl PhyFormat {
    /// The format of `rate`.
    pub const fn of_rate(rate: PhyRate) -> Self {
        match rate {
            PhyRate::Legacy(_) => Self::NonHt,
            PhyRate::Ht(_) => Self::Ht,
            PhyRate::He(_) => Self::He,
        }
    }
}

/// The channel widths a backend sends and receives each PPDU format at: the
/// pairs of a format and a width it offers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FormatWidths {
    /// Non-HT.
    pub non_ht: Set<Width>,
    /// HT.
    pub ht: Set<Width>,
    /// HE.
    pub he: Set<Width>,
}

impl FormatWidths {
    /// The widths `format` is offered at.
    #[optimize(speed)] pub const fn of(self, format: PhyFormat) -> Set<Width> {
        match format {
            PhyFormat::NonHt => self.non_ht,
            PhyFormat::Ht => self.ht,
            PhyFormat::He => self.he,
        }
    }

    /// Every width some format is offered at: the channels the backend
    /// tunes to.
    pub const fn channels(self) -> Set<Width> {
        self.non_ht.union(self.ht).union(self.he)
    }

    /// The Supported Channel Width Set an HE Capabilities element carries
    /// for HE's widths in `bands`, or `None` where a band's rule cannot say
    /// them: in the 2.4 GHz band, B0 is 40 MHz; in the 5 GHz band, B1 is 40
    /// and 80 MHz together, so 40 MHz alone has no encoding, and a set
    /// naming no band has no element.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.3; see
    /// [`HeChannelWidthSet`].
    pub const fn he_channel_width_set(self, bands: Set<Band>) -> Option<HeChannelWidthSet> {
        let wide = self.he.includes(Width::Mhz40.set());
        if bands.is_empty() {
            return None;
        }
        let mut field = HeChannelWidthSet::MHZ20;
        if bands.includes(Band::Ghz2_4.set()) && wide {
            field = field.union(HeChannelWidthSet::GHZ2_4_MHZ40);
        }
        if bands.includes(Band::Ghz5.set()) && wide {
            return None;
        }
        Some(field)
    }
}

/// Whether a backend serves one capability: one fact of the backend.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Support {
    /// It does not.
    Unsupported,
    /// It does.
    Supported,
}

impl Support {
    /// Whether it does.
    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Supported)
    }

    /// Whether whoever states this states no more than `chip` does.
    const fn within(self, chip: Self) -> bool {
        chip.is_supported() || !self.is_supported()
    }
}

/// The rates of a backend, both ways: it sends each, and receives a frame of each that is sent to it.
///
/// Above the port they bound what goes out, and they are what a role says of itself in its HT
/// Capabilities: a sender goes by the bit of who receives (IEEE Std 802.11-2024, 10.17 for the
/// short guard interval). So a rate that is only sent, or only received, is not here.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RateSupport {
    /// DSSS and CCK rates, in the 2.4 GHz band only.
    pub dsss_cck: Support,
    /// OFDM rates 6 through 54 Mb/s.
    pub ofdm: Support,
    /// The highest HT MCS; `None` without HT.
    pub ht_max_mcs: Option<HtMcs>,
    /// The widths of an HT frame at which its guard interval may be the short one.
    pub ht_short_guard: Set<Width>,
    /// The highest HE SU MCS; `None` without HE.
    pub he_max_mcs: Option<HeMcs>,
    /// HE dual carrier modulation.
    pub he_dcm: Support,
    /// LDPC coding of HE PPDUs.
    pub he_ldpc: Support,
    /// Spatial streams of HT and HE rates.
    pub spatial_streams: SpatialStreams,
}

impl RateSupport {
    /// Whether the backend has `rate`; its bandwidth against the format's
    /// widths and the channel is checked by
    /// [`LowerMacCapabilities::supports_rate`].
    #[optimize(speed)] pub const fn supports(self, rate: PhyRate) -> bool {
        match rate {
            PhyRate::Legacy(rate) => {
                if rate.is_ofdm() {
                    self.ofdm.is_supported()
                } else {
                    self.dsss_cck.is_supported()
                }
            }
            PhyRate::Ht(rate) => match self.ht_max_mcs {
                Some(max) => {
                    rate.mcs().index() <= max.index()
                        && rate.mcs().spatial_streams().count() <= self.spatial_streams.count()
                        && (!rate.short_gi()
                            || match Width::of_bandwidth(rate.bandwidth()) {
                                Some(width) => self.ht_short_guard.includes(width.set()),
                                None => false,
                            })
                }
                None => false,
            },
            PhyRate::He(rate) => match self.he_max_mcs {
                Some(max) => {
                    rate.mcs().index() <= max.index()
                        && rate.spatial_streams().count() <= self.spatial_streams.count()
                        && (!rate.dcm() || self.he_dcm.is_supported())
                        && (matches!(rate.fec(), FecCoding::Bcc) || self.he_ldpc.is_supported())
                }
                None => false,
            },
        }
    }
}

/// The octets of an MPDU, without its FCS and MIC: as many as a PPDU's length field of 16
/// bits can say.
pub type MpduOctets = Length<{ u16::MAX as usize }>;

/// The parametric limits of a backend: which values of the base port's
/// operations it accepts. It does not change while the port exists.
///
/// Constructors of checked values refuse inputs outside these limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LowerMacCapabilities {
    /// Radio bands the backend can tune to.
    pub bands: Set<Band>,
    /// The widths each PPDU format is offered at.
    pub formats: FormatWidths,
    /// Its rates and their PHY constraints.
    pub rates: RateSupport,
    /// What it aggregates.
    pub ampdu: AmpduCapabilities,
    /// The longest MPDU a transmit buffer holds, without FCS
    /// and MIC.
    pub max_mpdu_length: MpduOctets,
    /// The receive rules a station interface may request.
    pub station_receive_filters: ReceiveFilter,
    /// The receive rules an access-point interface may request.
    pub access_point_receive_filters: ReceiveFilter,
    /// Highest TID of a receive Block Ack agreement.
    pub rx_block_ack_max_tid: Tid,
    /// Largest receive Block Ack window; `None` when it runs no agreement.
    pub rx_block_ack_max_window: Option<BlockAckWindow>,
    /// Whether the backend delivers a received MPDU carrying an A-MSDU
    /// inside an A-MPDU of a receive Block Ack agreement. Only then does
    /// the recipient grant an originator's request for A-MSDUs in the
    /// agreement (IEEE Std 802.11-2024 9.4.1.13, A-MSDU Supported).
    pub rx_amsdu_in_ampdu: bool,
    /// Largest AIFSN an EDCA record may carry.
    pub edca_max_aifsn: U8<4>,
    /// Largest contention-window exponent (`ECWmin`, `ECWmax`) an EDCA
    /// record may carry.
    pub edca_max_cw_exponent: U8<4>,
    /// Largest TXOP limit retained by the backend.
    /// An access sends a single frame.
    pub edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit,
}

impl LowerMacCapabilities {
    /// Whether the backend tunes to `channel`.
    pub const fn supports_channel(self, channel: Channel) -> bool {
        self.bands.includes(channel.band().set())
            && self
                .formats
                .channels()
                .includes(Width::of(channel.width()).set())
    }

    /// The HE-MCSs of one stream that the backend sends and receives, as the elements of HE name them;
    /// none without HE.
    pub const fn he_one_stream(self) -> HeMcsNssSupport {
        if self.formats.he.is_empty() {
            HeMcsNssSupport::NotSupported
        } else {
            HeMcsNssSupport::up_to(self.rates.he_max_mcs)
        }
    }

    /// Whether the backend sends `rate` on `channel`.
    #[optimize(speed)] pub const fn supports_rate(self, rate: PhyRate, channel: Channel) -> bool {
        let dsss_in_5ghz = matches!(channel.band(), Band::Ghz5)
            && matches!(rate, PhyRate::Legacy(legacy) if !legacy.is_ofdm());
        self.rates.supports(rate)
            && !dsss_in_5ghz
            && match Width::of_bandwidth(rate.bandwidth()) {
                Some(width) => self
                    .formats
                    .of(PhyFormat::of_rate(rate))
                    .includes(width.set()),
                None => false,
            }
            && rate.bandwidth().width().fits(channel.bandwidth())
    }

    /// The largest minimum subframe an aggregate at a rate the backend sends
    /// asks: its fastest rates' at the longest spacing.
    pub const fn largest_minimum_subframe(self) -> SubframeDistance {
        let ht = self
            .largest_ht(Width::Mhz20)
            .longer(self.largest_ht(Width::Mhz40));
        let he = self
            .largest_he(Width::Mhz20)
            .longer(self.largest_he(Width::Mhz40));
        ht.longer(he)
    }

    /// [`Self::largest_minimum_subframe`] of the HT rates at `width`.
    const fn largest_ht(self, width: Width) -> SubframeDistance {
        let mut largest = SubframeDistance::ZERO;
        let mut index = 0;
        // The short one is the faster, and so asks for the larger.
        let guard = if self.rates.ht_short_guard.includes(width.set()) {
            HtGuardInterval::Short
        } else {
            HtGuardInterval::Normal
        };
        while let Some(mcs) = HtMcs::new(index)
            && let Some(rate) = HtRate::new(mcs, width.bandwidth(), guard)
        {
            index = index.saturating_add(1);
            if self.formats.ht.includes(width.set()) && self.rates.supports(PhyRate::Ht(rate)) {
                largest = largest.longer(rate.minimum_subframe(MinimumMpduStartSpacing::Us16));
            }
        }
        largest
    }

    /// [`Self::largest_minimum_subframe`] of the HE rates at `width`: DCM
    /// halves a rate, and the coding does not change it.
    const fn largest_he(self, width: Width) -> SubframeDistance {
        let fec = if self.rates.he_ldpc.is_supported() {
            FecCoding::Ldpc
        } else {
            FecCoding::Bcc
        };
        let mut largest = SubframeDistance::ZERO;
        let mut streams = 1;
        while let Some(count) = SpatialStreams::new(streams) {
            streams = streams.saturating_add(1);
            let mut index = 0;
            while let Some(mcs) = HeMcs::new(index)
                && let Some(rate) = HeRate::new(
                    mcs,
                    count,
                    width.bandwidth(),
                    HeGiLtf::Ltf1xGi800Ns,
                    fec,
                    Dcm::NotUsed,
                )
            {
                index = index.saturating_add(1);
                if self.formats.he.includes(width.set()) && self.rates.supports(PhyRate::He(rate)) {
                    largest = largest.longer(rate.minimum_subframe(MinimumMpduStartSpacing::Us16));
                }
            }
        }
        largest
    }

    /// The first of these that `chip` does not have, by its name; `None` where it has all.
    ///
    /// An image states its own set, its chip's narrowed (`..CAPS`), and the port that is made for
    /// it holds the one against the other as it is built. So a format, a width or a rate that an
    /// image leaves out is not offered, not asked for and not answered, and one that its chip has
    /// not does not build.
    pub const fn beyond(&self, chip: &Self) -> Option<&'static str> {
        let (own, has) = (&self.formats, &chip.formats);
        let (sends, can) = (&self.rates, &chip.rates);
        let limits = [
            (chip.bands.includes(self.bands), "bands"),
            (has.non_ht.includes(own.non_ht), "formats.non_ht"),
            (has.ht.includes(own.ht), "formats.ht"),
            (has.he.includes(own.he), "formats.he"),
            (sends.dsss_cck.within(can.dsss_cck), "rates.dsss_cck"),
            (sends.ofdm.within(can.ofdm), "rates.ofdm"),
            (
                match (sends.ht_max_mcs, can.ht_max_mcs) {
                    (None, _) => true,
                    (Some(_), None) => false,
                    (Some(own), Some(most)) => own.index() <= most.index(),
                },
                "rates.ht_max_mcs",
            ),
            (
                can.ht_short_guard.includes(sends.ht_short_guard),
                "rates.ht_short_guard",
            ),
            (
                match (sends.he_max_mcs, can.he_max_mcs) {
                    (None, _) => true,
                    (Some(_), None) => false,
                    (Some(own), Some(most)) => own.index() <= most.index(),
                },
                "rates.he_max_mcs",
            ),
            (sends.he_dcm.within(can.he_dcm), "rates.he_dcm"),
            (sends.he_ldpc.within(can.he_ldpc), "rates.he_ldpc"),
            (
                sends.spatial_streams.count() <= can.spatial_streams.count(),
                "rates.spatial_streams",
            ),
            (
                self.ampdu.max_subframes.get() <= chip.ampdu.max_subframes.get(),
                "ampdu.max_subframes",
            ),
            (
                chip.ampdu.formats.includes(self.ampdu.formats),
                "ampdu.formats",
            ),
            (
                self.ampdu.max_length.within(chip.ampdu.max_length),
                "ampdu.max_length",
            ),
            (
                self.max_mpdu_length.get() <= chip.max_mpdu_length.get(),
                "max_mpdu_length",
            ),
            (
                chip.station_receive_filters
                    .includes(self.station_receive_filters),
                "station_receive_filters",
            ),
            (
                chip.access_point_receive_filters
                    .includes(self.access_point_receive_filters),
                "access_point_receive_filters",
            ),
            (
                self.rx_block_ack_max_tid.get() <= chip.rx_block_ack_max_tid.get(),
                "rx_block_ack_max_tid",
            ),
            (
                match (self.rx_block_ack_max_window, chip.rx_block_ack_max_window) {
                    (None, _) => true,
                    (Some(_), None) => false,
                    (Some(own), Some(most)) => own.get() <= most.get(),
                },
                "rx_block_ack_max_window",
            ),
            (
                chip.rx_amsdu_in_ampdu || !self.rx_amsdu_in_ampdu,
                "rx_amsdu_in_ampdu",
            ),
            (
                self.edca_max_aifsn.get() <= chip.edca_max_aifsn.get(),
                "edca_max_aifsn",
            ),
            (
                self.edca_max_cw_exponent.get() <= chip.edca_max_cw_exponent.get(),
                "edca_max_cw_exponent",
            ),
            (
                self.edca_max_txop_limit.units() <= chip.edca_max_txop_limit.units(),
                "edca_max_txop_limit",
            ),
        ];
        let mut limits: &[(bool, &'static str)] = &limits;
        while let Some(((within, name), rest)) = limits.split_first() {
            if !*within {
                return Some(name);
            }
            limits = rest;
        }
        None
    }

    /// The receive rules an interface of `role` may request.
    pub const fn receive_filters(self, role: VifRole) -> ReceiveFilter {
        match role {
            VifRole::Station => self.station_receive_filters,
            VifRole::AccessPoint => self.access_point_receive_filters,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AmpduLengthTable, ChainLength, LongestAmpdu, ReceiveRule};
    use oer_protocols_ieee80211_wire::{
        channel::Ghz2_4Channel,
        phy::{Dcm, HeGiLtf, HeRate, HtGuardInterval, HtRate, SpatialStreams},
    };

    fn capabilities(ht: Set<Width>) -> LowerMacCapabilities {
        LowerMacCapabilities {
            bands: Band::Ghz2_4.set(),
            formats: FormatWidths {
                non_ht: Width::Mhz20.set(),
                ht,
                he: Width::Mhz20.set(),
            },
            rates: RateSupport {
                dsss_cck: Support::Supported,
                ofdm: Support::Supported,
                ht_max_mcs: HtMcs::new(7),
                ht_short_guard: ht,
                he_max_mcs: HeMcs::new(9),
                he_dcm: Support::Supported,
                he_ldpc: Support::Supported,
                spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
            },
            ampdu: AmpduCapabilities::NONE,
            max_mpdu_length: crate::MpduOctets::constant::<2304>(),
            station_receive_filters: ReceiveRule::BSS_MEMBER,
            access_point_receive_filters: ReceiveRule::BSS_MEMBER,
            rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
            rx_block_ack_max_window: Some(
                oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
            ),
            rx_amsdu_in_ampdu: true,
            edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
            edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
            edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
                u16::MAX,
            ),
        }
    }

    /// A set lies in its chip's as it is and with a thing less, and each thing more is told by its
    /// name.
    #[test]
    fn what_a_chip_does_not_have_is_named() {
        let chip = LowerMacCapabilities {
            rates: RateSupport {
                he_dcm: Support::Unsupported,
                ..capabilities(Width::Mhz20.set()).rates
            },
            rx_amsdu_in_ampdu: false,
            ..capabilities(Width::Mhz20.set())
        };
        assert_eq!(chip.beyond(&chip), None);
        let less = LowerMacCapabilities {
            formats: FormatWidths {
                he: Set::EMPTY,
                ..chip.formats
            },
            rates: RateSupport {
                he_max_mcs: None,
                he_ldpc: Support::Unsupported,
                ..chip.rates
            },
            rx_block_ack_max_window: None,
            ..chip
        };
        assert_eq!(less.beyond(&chip), None);
        assert_eq!(chip.beyond(&less), Some("formats.he"));

        let aggregates = |lengths| AmpduCapabilities {
            max_subframes: ChainLength::constant::<2>(),
            formats: PhyFormat::Ht.set(),
            max_length: lengths,
        };
        const LONG: AmpduLengthTable =
            AmpduLengthTable::uniform(Some(LongestAmpdu::constant::<65_535>()));
        const SHORT: AmpduLengthTable = {
            let mut table = LONG;
            table.he[3][2][11] = Some(LongestAmpdu::constant::<65_534>());
            table
        };
        let aggregating = LowerMacCapabilities {
            ampdu: aggregates(&SHORT),
            ..chip
        };
        type Caps = LowerMacCapabilities;
        let more: [(&str, Caps, Caps); 10] = [
            (
                "bands",
                chip,
                Caps {
                    bands: Set::EMPTY,
                    ..chip
                },
            ),
            ("formats.ht", capabilities(Width::Mhz40.set()), chip),
            (
                "rates.ht_max_mcs",
                chip,
                Caps {
                    rates: RateSupport {
                        ht_max_mcs: HtMcs::new(6),
                        ..chip.rates
                    },
                    ..chip
                },
            ),
            (
                "rates.ht_short_guard",
                chip,
                Caps {
                    rates: RateSupport {
                        ht_short_guard: Set::EMPTY,
                        ..chip.rates
                    },
                    ..chip
                },
            ),
            (
                "rates.he_dcm",
                Caps {
                    rates: RateSupport {
                        he_dcm: Support::Supported,
                        ..chip.rates
                    },
                    ..chip
                },
                chip,
            ),
            ("ampdu.max_subframes", aggregating, chip),
            (
                "ampdu.max_length",
                Caps {
                    ampdu: aggregates(&LONG),
                    ..chip
                },
                aggregating,
            ),
            (
                "max_mpdu_length",
                Caps {
                    max_mpdu_length: crate::MpduOctets::constant::<2305>(),
                    ..chip
                },
                chip,
            ),
            (
                "rx_block_ack_max_window",
                chip,
                Caps {
                    rx_block_ack_max_window: None,
                    ..chip
                },
            ),
            (
                "rx_amsdu_in_ampdu",
                Caps {
                    rx_amsdu_in_ampdu: true,
                    ..chip
                },
                chip,
            ),
        ];
        for (name, own, chip) in more {
            assert_eq!(own.beyond(&chip), Some(name));
        }
    }

    /// One stream at 20 MHz: HT's MCS 7 asks 145 octets at 16 us and HE's
    /// MCS 9 230, of whichever format the backend offers; at 40 MHz HT's
    /// asks 300.
    #[test]
    fn the_largest_minimum_subframe_is_the_fastest_offered_rate_s() {
        let narrow = capabilities(Width::Mhz20.set());
        assert_eq!(narrow.largest_minimum_subframe().get(), 230);
        let wide = capabilities(Width::Mhz20.set().union(Width::Mhz40.set()));
        assert_eq!(wide.largest_minimum_subframe().get(), 300);
        let no_he = LowerMacCapabilities {
            rates: RateSupport {
                he_max_mcs: None,
                ..narrow.rates
            },
            ..narrow
        };
        assert_eq!(no_he.largest_minimum_subframe().get(), 145);
        let long_guard = LowerMacCapabilities {
            rates: RateSupport {
                ht_short_guard: Set::EMPTY,
                ..no_he.rates
            },
            ..no_he
        };
        assert_eq!(long_guard.largest_minimum_subframe().get(), 130);
    }

    /// The short guard interval is there at the widths that say it.
    #[test]
    fn a_short_guard_interval_is_of_its_width() {
        let both = Width::Mhz20.set().union(Width::Mhz40.set());
        let channel = Channel::from(Ghz2_4Channel::new(6, ChannelWidth::Mhz40Above).unwrap());
        for short in [Set::EMPTY, Width::Mhz20.set(), Width::Mhz40.set(), both] {
            let mut port = capabilities(both);
            port.rates.ht_short_guard = short;
            for width in [Width::Mhz20, Width::Mhz40] {
                let has = |guard| {
                    let mcs = HtMcs::new(7).unwrap();
                    let rate = HtRate::new(mcs, width.bandwidth(), guard).unwrap();
                    port.supports_rate(PhyRate::Ht(rate), channel)
                };
                assert!(has(HtGuardInterval::Normal));
                assert_eq!(has(HtGuardInterval::Short), short.contains(width));
            }
        }
    }

    /// A rate is sent at a bandwidth its format is offered at: on a 40 MHz
    /// channel, with HT at 20 and 40 MHz and HE at 20 MHz, an HT rate at
    /// 40 MHz is sent and an HE rate at 40 MHz is not; with HT at 20 MHz
    /// only, neither is.
    #[test]
    fn a_rate_is_sent_at_the_widths_of_its_format() {
        let channel = Channel::from(Ghz2_4Channel::new(6, ChannelWidth::Mhz40Above).unwrap());
        let ht = PhyRate::Ht(
            HtRate::new(
                HtMcs::new(7).unwrap(),
                PpduBandwidth::Mhz40,
                HtGuardInterval::Normal,
            )
            .unwrap(),
        );
        let he = PhyRate::He(
            HeRate::new(
                HeMcs::new(7).unwrap(),
                SpatialStreams::ONE,
                PpduBandwidth::Mhz40,
                HeGiLtf::Ltf2xGi800Ns,
                FecCoding::Bcc,
                Dcm::NotUsed,
            )
            .unwrap(),
        );
        let wide = capabilities(Width::Mhz20.set().union(Width::Mhz40.set()));
        assert!(wide.supports_channel(channel));
        assert!(wide.supports_rate(ht, channel));
        assert!(!wide.supports_rate(he, channel));
        let narrow = capabilities(Width::Mhz20.set());
        assert!(!narrow.supports_rate(ht, channel));
        assert!(!narrow.supports_rate(he, channel));
    }
}
