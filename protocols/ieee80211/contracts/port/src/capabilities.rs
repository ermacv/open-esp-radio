//! What a lower-MAC backend supports and what it performs autonomously.

use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::{
    channel::{Band, Channel, ChannelWidth},
    he::HeChannelWidthSet,
    ht::MinimumMpduStartSpacing,
    phy::{
        Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, PhyRate,
        PpduBandwidth, SpatialStreams,
    },
    qos::WmmAccessCategory,
};

use crate::control::{ReceiveFilter, VifRole};
use oer_portable_values_bounded::Set;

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
    pub const fn of_bandwidth(bandwidth: PpduBandwidth) -> Option<Self> {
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
    pub const fn of(self, format: PhyFormat) -> Set<Width> {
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
    /// SOURCE: IEEE Std 802.11ax-2021, 9.4.2.248.3; see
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
}

/// The rates a backend sends.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RateSupport {
    /// DSSS and CCK rates, in the 2.4 GHz band only.
    pub dsss_cck: Support,
    /// OFDM rates 6 through 54 Mb/s.
    pub ofdm: Support,
    /// The highest HT MCS; `None` without HT.
    pub ht_max_mcs: Option<HtMcs>,
    /// The highest HE SU MCS; `None` without HE.
    pub he_max_mcs: Option<HeMcs>,
    /// HE dual carrier modulation.
    pub he_dcm: Support,
    /// LDPC coding of HE PPDUs.
    pub he_ldpc: Support,
    /// Spatial streams of HT and HE rates.
    pub spatial_streams: u8,
}

impl RateSupport {
    /// Whether the backend sends `rate`; its bandwidth against the format's
    /// widths and the channel is checked by
    /// [`LowerMacCapabilities::supports_rate`].
    pub const fn supports(self, rate: PhyRate) -> bool {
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
                        && rate.mcs().spatial_streams() <= self.spatial_streams
                }
                None => false,
            },
            PhyRate::He(rate) => match self.he_max_mcs {
                Some(max) => {
                    rate.mcs().index() <= max.index()
                        && rate.spatial_streams().count() <= self.spatial_streams
                        && (!rate.dcm() || self.he_dcm.is_supported())
                        && (matches!(rate.fec(), FecCoding::Bcc) || self.he_ldpc.is_supported())
                }
                None => false,
            },
        }
    }
}

oer_portable_values_bounded::members! {
    /// A piece of work a backend performs without software on the air timeline.
    ///
    /// The first six are below the port on every backend that has them; the
    /// others are work portable code performs above the port unless the
    /// backend reports it, in which case the portable owner delegates instead.
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum HardwareService {
        /// Append the FCS to every transmitted MPDU and check it on reception.
        Fcs,
        /// Send the ACK a received individually addressed frame solicits.
        ImmediateAck,
        /// Count down a chosen CSMA/CA backoff and arbitrate the medium.
        BackoffCountdown,
        /// Encrypt and authenticate protected frames with an installed key.
        CipherTransform,
        /// Match received A-MPDUs against receive Block Ack agreements and
        /// answer them with a BlockAck.
        RxBlockAckMatching,
        /// Capture the BlockAck answering a transmitted A-MPDU.
        TxBlockAckCapture,
        /// Assign sequence numbers.
        SequenceNumbers,
        /// Select the key of an outgoing frame.
        KeySelection,
        /// Reorder received MPDUs of a Block Ack agreement.
        RxReorder,
        /// Select the MPDUs a following A-MPDU attempt retransmits.
        AmpduRetrySelection,
    }
}

/// The work a backend performs without software on the air timeline: the
/// contract's term for its set of [`HardwareService`]s.
pub type HardwareServices = Set<HardwareService>;

/// The parametric limits of a backend: which values of the base port's
/// operations it accepts. It does not change while the port exists.
///
/// Constructors of checked values refuse inputs outside these limits. An
/// optional feature states its own limits in its own capabilities, as a
/// port states what it aggregates
/// ([`RadioPort::ampdu_capabilities`](crate::RadioPort::ampdu_capabilities)).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LowerMacCapabilities {
    /// Radio bands the backend can tune to.
    pub bands: Set<Band>,
    /// The widths each PPDU format is offered at.
    pub formats: FormatWidths,
    /// Transmit rates and their PHY constraints.
    pub rates: RateSupport,
    /// MAC work the backend performs autonomously.
    pub services: HardwareServices,
    /// Transmit queues, each holding at most one attempt in flight: one or
    /// four. With four, queue `n` serves the access category whose ACI is
    /// `n`; with one, every access category shares it. See
    /// [`Self::tx_queue`].
    pub tx_queues: u8,
    /// The longest MPDU a transmit buffer holds, without FCS
    /// and MIC.
    pub max_mpdu_length: u16,
    /// The lowest [`TxPower::MaxDbm`](crate::TxPower::MaxDbm) ceiling the
    /// backend applies; `None` when it applies none.
    pub tx_power_ceiling_min_dbm: Option<oer_protocols_ieee80211_wire::power::Dbm>,
    /// The PPDU formats that send an individually addressed frame with
    /// [`TxResponse::None`](crate::TxResponse::None).
    pub individual_no_ack: Set<PhyFormat>,
    /// The receive rules a station interface may request.
    pub station_receive_filters: ReceiveFilter,
    /// The receive rules an access-point interface may request.
    pub access_point_receive_filters: ReceiveFilter,
    /// Highest TID of a receive Block Ack agreement.
    pub rx_block_ack_max_tid: Tid,
    /// Largest receive Block Ack window.
    pub rx_block_ack_max_window: u16,
    /// Whether the backend delivers a received MPDU carrying an A-MSDU
    /// inside an A-MPDU of a receive Block Ack agreement. Only then does
    /// the recipient grant an originator's request for A-MSDUs in the
    /// agreement (IEEE Std 802.11-2020 9.4.1.13, A-MSDU Supported).
    pub rx_amsdu_in_ampdu: bool,
    /// Largest AIFSN an EDCA record may carry.
    pub edca_max_aifsn: u8,
    /// Largest contention-window exponent (`ECWmin`, `ECWmax`) an EDCA
    /// record may carry.
    pub edca_max_cw_exponent: u8,
    /// Largest TXOP limit retained by the backend.
    /// An access sends a single frame.
    pub edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit,
}

/// The larger of two octet counts.
const fn larger(one: u32, two: u32) -> u32 {
    if one > two { one } else { two }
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

    /// Whether the backend sends `rate` on `channel`.
    pub const fn supports_rate(self, rate: PhyRate, channel: Channel) -> bool {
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
            && rate.bandwidth().mhz() <= channel.bandwidth_mhz()
    }

    /// The largest minimum subframe an aggregate at a rate the backend sends
    /// asks: its fastest rates' at the longest spacing.
    pub const fn largest_minimum_subframe(self) -> u32 {
        larger(
            larger(self.largest_ht(Width::Mhz20), self.largest_ht(Width::Mhz40)),
            larger(self.largest_he(Width::Mhz20), self.largest_he(Width::Mhz40)),
        )
    }

    /// [`Self::largest_minimum_subframe`] of the HT rates at `width`.
    const fn largest_ht(self, width: Width) -> u32 {
        let mut largest = 0;
        let mut index = 0;
        while let Some(mcs) = HtMcs::new(index)
            && let Some(rate) = HtRate::new(mcs, width.bandwidth(), HtGuardInterval::Short)
        {
            index = index.saturating_add(1);
            if self.formats.ht.includes(width.set()) && self.rates.supports(PhyRate::Ht(rate)) {
                largest = larger(
                    largest,
                    rate.minimum_subframe(MinimumMpduStartSpacing::Us16),
                );
            }
        }
        largest
    }

    /// [`Self::largest_minimum_subframe`] of the HE rates at `width`: DCM
    /// halves a rate, and the coding does not change it.
    const fn largest_he(self, width: Width) -> u32 {
        let fec = if self.rates.he_ldpc.is_supported() {
            FecCoding::Ldpc
        } else {
            FecCoding::Bcc
        };
        let mut largest = 0;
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
                    largest = larger(
                        largest,
                        rate.minimum_subframe(MinimumMpduStartSpacing::Us16),
                    );
                }
            }
        }
        largest
    }

    /// The queue an attempt of `access_category` occupies.
    pub const fn tx_queue(self, access_category: WmmAccessCategory) -> u8 {
        if self.tx_queues >= 4 {
            access_category as u8
        } else {
            0
        }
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
    use crate::ReceiveRule;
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
                he_max_mcs: HeMcs::new(9),
                he_dcm: Support::Supported,
                he_ldpc: Support::Supported,
                spatial_streams: 1,
            },
            services: HardwareService::Fcs.set(),
            tx_queues: 4,
            max_mpdu_length: 2304,
            tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
            individual_no_ack: PhyFormat::NonHt.set(),
            station_receive_filters: ReceiveRule::BSS_MEMBER,
            access_point_receive_filters: ReceiveRule::BSS_MEMBER,
            rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
            rx_block_ack_max_window: 64,
            rx_amsdu_in_ampdu: true,
            edca_max_aifsn: 15,
            edca_max_cw_exponent: 10,
            edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
                u16::MAX,
            ),
        }
    }

    /// One stream at 20 MHz: HT's MCS 7 asks 145 octets at 16 us and HE's
    /// MCS 9 230, of whichever format the backend offers; at 40 MHz HT's
    /// asks 300.
    #[test]
    fn the_largest_minimum_subframe_is_the_fastest_offered_rate_s() {
        let narrow = capabilities(Width::Mhz20.set());
        assert_eq!(narrow.largest_minimum_subframe(), 230);
        let wide = capabilities(Width::Mhz20.set().union(Width::Mhz40.set()));
        assert_eq!(wide.largest_minimum_subframe(), 300);
        let no_he = LowerMacCapabilities {
            rates: RateSupport {
                he_max_mcs: None,
                ..narrow.rates
            },
            ..narrow
        };
        assert_eq!(no_he.largest_minimum_subframe(), 145);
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
