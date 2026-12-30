//! The channels of an instance, made once where it is put together, and what may be done on each.
//!
//! Where one may transmit is the regulatory domain's to say. It is asked for a list, once, and an
//! instance keeps what it answered as types: on an [`ActiveChannel`] the radio may begin to transmit;
//! on any other [`SupportedChannel`] it may be tuned to and heard. For a country that the build names
//! the list is a constant, and one with a channel that the domain or the chip refuses does not build.
//!
//! An [`InstanceChannel`] is what an instance's channels are:
//!
//! - of a station alone a [`StationChannel`]: a scan asks on an active one and listens on another;
//! - of an access point, alone or beside a station, a [`BssChannel`]: an active one of its band, on
//!   which its advertisement can be sent. The access point may be wherever the station is, so it follows
//!   a join by its announced move, and nothing refuses that as the instance runs. The price: such an
//!   instance does not see a network where its access point may not be, nor one of another band.
//!
//! ```
//! # use oer_protocols_ieee80211_contracts_lower_mac::*;
//! # use oer_protocols_radio_regulatory::*;
//! # use oer_protocols_ieee80211_wire::ap::profile::*;
//! # use oer_protocols_ieee80211_wire::country::BssCountry;
//! # use oer_protocols_ieee80211_wire::extensions::wmm::*;
//! # use oer_protocols_ieee80211_wire::ht::*;
//! # const ADVERTISEMENT: Advertisement = Advertisement::new(
//! #     LegacyRates::DSSS_BASIC,
//! #     HtLocalCapabilities::new(HtCapabilityInfo::from_bytes([0, 0]), HtAmpduParameters::from_bytes([3])),
//! #     WmmParameterSet::new(oer_portable_values_bounded::bits::U8::constant::<0>(), Uapsd::NotSupported, [WmmAcParameters {
//! #         admission_control_mandatory: false,
//! #         aifsn: oer_portable_values_bounded::bits::U8::constant::<3>(),
//! #         ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
//! #         ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
//! #         txop_limit: TxopLimit::new(0),
//! #     }; 4]),
//! #     oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([1, 0]),
//! # ).unwrap();
//! # struct Chip;
//! # impl Ieee80211Capabilities for Chip {
//! #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//! #         bands: Band::Ghz2_4.set().union(Band::Ghz5.set()),
//! #         formats: FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
//! #         rates: RateSupport {
//! #             dsss_cck: Support::Supported,
//! #             ofdm: Support::Supported,
//! #             ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
//! #             ht_short_guard: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20.set(),
//! #             he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
//! #             he_dcm: Support::Unsupported,
//! #             he_ldpc: Support::Unsupported,
//! #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
//! #         },
//! #         ampdu: AmpduCapabilities::NONE,
//! #         max_mpdu_length: MpduOctets::constant::<2304>(),
//! #         station_receive_filters: ReceiveRule::BSS_MEMBER,
//! #         access_point_receive_filters: ReceiveRule::BSS_MEMBER,
//! #         rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
//! #         rx_block_ack_max_window: Some(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>()),
//! #         rx_amsdu_in_ampdu: true,
//! #         edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
//! #         edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
//! #         edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
//! #     };
//! # }
//! # const fn number(number: u8) -> Channel {
//! #     match Channel::ghz2_4(number, ChannelWidth::Mhz20) { Ok(channel) => channel, Err(_) => panic!("a channel") }
//! # }
//! /// A country that lets one begin on channels 1 and 36, and on channel 13 listen alone.
//! const COUNTRY: RegulatoryDomain = {
//!     const SPANS: [FrequencySpan; 3] = [
//!         FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_460_000)).unwrap(),
//!         FrequencySpan::new(Kilohertz::new(2_460_000), Kilohertz::new(2_483_000)).unwrap(),
//!         FrequencySpan::new(Kilohertz::new(5_170_000), Kilohertz::new(5_190_000)).unwrap(),
//!     ];
//!     const RULES: &[Rule] = &[
//!         Rule::new(SPANS[0], Kilohertz::new(40_000), Mbm::new(2_000), oer_portable_values_bounded::Set::EMPTY),
//!         Rule::new(SPANS[1], Kilohertz::new(40_000), Mbm::new(2_000), RuleFlag::NoIr.set()),
//!         Rule::new(SPANS[2], Kilohertz::new(20_000), Mbm::new(2_000), oer_portable_values_bounded::Set::EMPTY),
//!     ];
//!     match (Country::new(*b"XX"), RULES) {
//!         (Ok(country), rules) => match RegulatoryDomain::new(country, rules) {
//!             Ok(domain) => domain,
//!             Err(_) => panic!("rules in order"),
//!         },
//!         _ => panic!("a country"),
//!     }
//! };
//! // A station alone listens on channel 13.
//! const STATION: [StationChannel<Chip>; 2] =
//!     match StationChannel::all(&COUNTRY, [number(1), number(13)]) {
//!         Ok(channels) => channels,
//!         Err(_) => panic!("a channel is refused"),
//!     };
//! assert!(matches!(STATION, [StationChannel::Active(_), StationChannel::Passive(_)]));
//! // With an access point it has channel 1.
//! const BOTH: [BssChannel<Chip>; 1] = match BssChannel::all(&COUNTRY, &ADVERTISEMENT, [number(1)]) {
//!     Ok(channels) => channels,
//!     Err(_) => panic!("a channel is refused"),
//! };
//! assert_eq!(BOTH[0].channel(), number(1));
//! // Its access point says that country, whose channel 1 is of the class 81, with its 20 dBm.
//! const SAYS: BssCountry = BssChannel::country(&BOTH);
//! assert_eq!(SAYS.as_bytes(), [7, 10, b'X', b'X', 4, 201, 81, 0, 1, 1, 20, 0]);
//! // What is refused says why.
//! let bss = |channel| BssChannel::<Chip>::all(&COUNTRY, &ADVERTISEMENT, [channel]);
//! assert_eq!(bss(number(13)), Err(ChannelRefused::ListenOnly));
//! assert_eq!(StationChannel::<Chip>::all(&COUNTRY, []), Err(ChannelRefused::Empty));
//! // Its rates name DSSS ones, which 5 GHz does not carry; and a BSS does not leave its band.
//! let ghz5 = Channel::ghz5(36, ChannelWidth::Mhz20).unwrap();
//! assert_eq!(bss(ghz5), Err(ChannelRefused::Advertisement));
//! assert_eq!(
//!     BssChannel::<Chip>::all(&COUNTRY, &ADVERTISEMENT, [number(1), ghz5]),
//!     Err(ChannelRefused::AnotherBand)
//! );
//! let wide = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap();
//! assert_eq!(bss(wide), Err(ChannelRefused::Chip));
//! assert_eq!(
//!     StationChannel::<Chip>::all(&COUNTRY, [number(1), number(14)]),
//!     Err(ChannelRefused::Domain(Refused::NotAllocated))
//! );
//! ```
//!
//! An instance with both roles whose station has a channel where its access point may not be does not
//! build:
//!
//! ```compile_fail,E0080
//! # use oer_protocols_ieee80211_contracts_lower_mac::*;
//! # use oer_protocols_radio_regulatory::*;
//! # use oer_protocols_ieee80211_wire::ap::profile::*;
//! # use oer_protocols_ieee80211_wire::extensions::wmm::*;
//! # use oer_protocols_ieee80211_wire::ht::*;
//! # const ADVERTISEMENT: Advertisement = Advertisement::new(
//! #     LegacyRates::DSSS_BASIC,
//! #     HtLocalCapabilities::new(HtCapabilityInfo::from_bytes([0, 0]), HtAmpduParameters::from_bytes([3])),
//! #     WmmParameterSet::new(oer_portable_values_bounded::bits::U8::constant::<0>(), Uapsd::NotSupported, [WmmAcParameters {
//! #         admission_control_mandatory: false,
//! #         aifsn: oer_portable_values_bounded::bits::U8::constant::<3>(),
//! #         ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
//! #         ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
//! #         txop_limit: TxopLimit::new(0),
//! #     }; 4]),
//! #     oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([1, 0]),
//! # ).unwrap();
//! # struct Chip;
//! # impl Ieee80211Capabilities for Chip {
//! #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//! #         bands: Band::Ghz2_4.set().union(Band::Ghz5.set()),
//! #         formats: FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
//! #         rates: RateSupport {
//! #             dsss_cck: Support::Supported,
//! #             ofdm: Support::Supported,
//! #             ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
//! #             ht_short_guard: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20.set(),
//! #             he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
//! #             he_dcm: Support::Unsupported,
//! #             he_ldpc: Support::Unsupported,
//! #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
//! #         },
//! #         ampdu: AmpduCapabilities::NONE,
//! #         max_mpdu_length: MpduOctets::constant::<2304>(),
//! #         station_receive_filters: ReceiveRule::BSS_MEMBER,
//! #         access_point_receive_filters: ReceiveRule::BSS_MEMBER,
//! #         rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
//! #         rx_block_ack_max_window: Some(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>()),
//! #         rx_amsdu_in_ampdu: true,
//! #         edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
//! #         edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
//! #         edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
//! #     };
//! # }
//! # const fn number(number: u8) -> Channel {
//! #     match Channel::ghz2_4(number, ChannelWidth::Mhz20) { Ok(channel) => channel, Err(_) => panic!("a channel") }
//! # }
//! /// A country that lets one begin on channels 1 and 36, and on channel 13 listen alone.
//! const COUNTRY: RegulatoryDomain = {
//!     const SPANS: [FrequencySpan; 3] = [
//!         FrequencySpan::new(Kilohertz::new(2_400_000), Kilohertz::new(2_460_000)).unwrap(),
//!         FrequencySpan::new(Kilohertz::new(2_460_000), Kilohertz::new(2_483_000)).unwrap(),
//!         FrequencySpan::new(Kilohertz::new(5_170_000), Kilohertz::new(5_190_000)).unwrap(),
//!     ];
//!     const RULES: &[Rule] = &[
//!         Rule::new(SPANS[0], Kilohertz::new(40_000), Mbm::new(2_000), oer_portable_values_bounded::Set::EMPTY),
//!         Rule::new(SPANS[1], Kilohertz::new(40_000), Mbm::new(2_000), RuleFlag::NoIr.set()),
//!         Rule::new(SPANS[2], Kilohertz::new(20_000), Mbm::new(2_000), oer_portable_values_bounded::Set::EMPTY),
//!     ];
//!     match (Country::new(*b"XX"), RULES) {
//!         (Ok(country), rules) => match RegulatoryDomain::new(country, rules) {
//!             Ok(domain) => domain,
//!             Err(_) => panic!("rules in order"),
//!         },
//!         _ => panic!("a country"),
//!     }
//! };
//! const BOTH: [BssChannel<Chip>; 2] =
//!     match BssChannel::all(&COUNTRY, &ADVERTISEMENT, [number(1), number(13)]) {
//!         Ok(channels) => channels,
//!         Err(_) => panic!("the access point may not be there"),
//!     };
//! let _ = BOTH;
//! ```
//!
//! Nor does the list of a station alone serve such an instance:
//!
//! ```compile_fail,E0308
//! # use oer_protocols_ieee80211_contracts_lower_mac::*;
//! fn for_both<K>(_: &[BssChannel<K>]) {}
//! fn put_together<K>(station: &[StationChannel<K>]) {
//!     for_both(station);
//! }
//! ```

use oer_protocols_radio_regulatory::{Initiate, Refused, RegulatoryDomain};

use crate::{Band, Channel, Ieee80211Capabilities, RegulatedChannel, SupportedChannel};
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, ApChannel};
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;

/// Why a channel is none of an instance's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelRefused {
    /// The country does not permit it.
    Domain(Refused),
    /// The chip does not tune to it.
    Chip,
    /// The country lets one listen there, and not begin to transmit.
    ListenOnly,
    /// It is of another band than the first one, and an access point does not leave its band.
    AnotherBand,
    /// The access point's advertisement cannot be sent there.
    Advertisement,
    /// The list names none.
    Empty,
}

mod sealed {
    pub trait Sealed {}
}

/// A channel of an instance, as its roles may use it: a [`StationChannel`] of a station alone, an
/// [`BssChannel`] of an instance with an access point.
pub trait InstanceChannel: sealed::Sealed + Copy + Eq + core::fmt::Debug + 'static {
    /// What the chip supports.
    type Caps: Ieee80211Capabilities;

    /// What an instance of these channels is told of its access point's beacons: their interval, or
    /// nothing where it has none.
    type Beacons: Copy + 'static;

    /// The channel as the port is tuned to it.
    fn supported(self) -> SupportedChannel<Self::Caps>;

    /// The channel, where one may begin to transmit on it.
    fn active(self) -> Option<ActiveChannel<Self::Caps>>;

    /// The channel.
    fn channel(self) -> Channel {
        self.supported().channel()
    }
}

/// `channel`, as `domain` permits it and `K` tunes to it.
const fn supported<K: Ieee80211Capabilities>(
    domain: &RegulatoryDomain,
    channel: Channel,
) -> Result<SupportedChannel<K>, ChannelRefused> {
    let regulated = RegulatedChannel::new(channel);
    let span = regulated.span();
    match domain.permit_span(regulated, span, span.width()) {
        Ok(permitted) => match SupportedChannel::new(permitted) {
            Some(channel) => Ok(channel),
            None => Err(ChannelRefused::Chip),
        },
        Err(refused) => Err(ChannelRefused::Domain(refused)),
    }
}

/// Each of a list's channels made of one of `$channels` by `$made`: a constant is made without a
/// closure's call.
macro_rules! each {
    ($channels:expr, |$channel:ident| $made:expr) => {{
        let all: &[Channel] = $channels.as_slice();
        let [$channel, ..] = all else {
            return Err(ChannelRefused::Empty);
        };
        let mut made = match $made {
            Ok(first) => [first; N],
            Err(refused) => return Err(refused),
        };
        let (mut places, mut rest) = (made.as_mut_slice(), all);
        while let ([place, places_left @ ..], [$channel, rest_left @ ..]) = (places, rest) {
            *place = match $made {
                Ok(channel) => channel,
                Err(refused) => return Err(refused),
            };
            (places, rest) = (places_left, rest_left);
        }
        Ok(made)
    }};
}

/// A channel on which the radio may begin to transmit: a scan may ask there. The domain's word alone
/// makes one.
pub struct ActiveChannel<K>(SupportedChannel<K>);

impl<K: Ieee80211Capabilities> ActiveChannel<K> {
    /// The channel as the port is tuned to it.
    pub const fn supported(self) -> SupportedChannel<K> {
        self.0
    }

    /// The channel.
    pub const fn channel(self) -> Channel {
        self.0.channel()
    }
}

/// A channel of an instance with an access point: the radio may begin to transmit there, and the access
/// point's advertisement can be sent.
pub struct BssChannel<K> {
    active: ActiveChannel<K>,
    says: ApChannel,
}

impl<K: Ieee80211Capabilities> BssChannel<K> {
    /// Each of `channels` as `domain` and the chip have it, for an access point that sends
    /// `advertisement`. They are of one band: a BSS does not leave its own, since what its clients'
    /// links are made of holds in that one alone.
    ///
    /// # Errors
    ///
    /// Why the first that is refused is, or that there is none.
    pub const fn all<const N: usize>(
        domain: &RegulatoryDomain,
        advertisement: &Advertisement,
        channels: [Channel; N],
    ) -> Result<[Self; N], ChannelRefused> {
        let [first, ..] = channels.as_slice() else {
            return Err(ChannelRefused::Empty);
        };
        let band = first.band();
        each!(channels, |channel| Self::of(
            domain,
            advertisement,
            band,
            *channel
        ))
    }

    const fn of(
        domain: &RegulatoryDomain,
        advertisement: &Advertisement,
        band: Band,
        channel: Channel,
    ) -> Result<Self, ChannelRefused> {
        let active = match StationChannel::of(domain, channel) {
            Ok(StationChannel::Active(active)) => active,
            Ok(StationChannel::Passive(_)) => return Err(ChannelRefused::ListenOnly),
            Err(refused) => return Err(refused),
        };
        match (band, channel.band()) {
            (Band::Ghz2_4, Band::Ghz2_4) | (Band::Ghz5, Band::Ghz5) => {}
            (Band::Ghz2_4, Band::Ghz5) | (Band::Ghz5, Band::Ghz2_4) => {
                return Err(ChannelRefused::AnotherBand);
            }
        }
        match ApChannel::new(channel, advertisement) {
            Some(says) => Ok(Self { active, says }),
            None => Err(ChannelRefused::Advertisement),
        }
    }

    /// What the access point of an instance of `channels` says of its country: the country that permitted
    /// them, each of them, and the most power that it allows there. A constant is made of a constant list.
    ///
    /// A list of none does not build.
    pub const fn country<const N: usize>(channels: &[Self; N]) -> BssCountry {
        const {
            if N == 0 {
                panic!("an instance has a channel");
            }
        }
        let mut ceilings = [None; Channel::COUNT];
        let (mut letters, mut band) = ([0; 2], Band::Ghz2_4);
        let mut rest = channels.as_slice();
        while let [channel, others @ ..] = rest {
            rest = others;
            let permitted = channel.supported().permitted();
            letters = permitted.country().code();
            band = channel.channel().band();
            *channel.channel().select_mut(&mut ceilings) = Some(permitted.eirp_limit().dbm());
        }
        BssCountry::new(letters, band, &ceilings)
    }

    /// The channel as the access point's frames name it.
    pub const fn says(self) -> ApChannel {
        self.says
    }

    /// The channel as the port is tuned to it.
    pub const fn supported(self) -> SupportedChannel<K> {
        self.active.0
    }

    /// The channel.
    pub const fn channel(self) -> Channel {
        self.active.channel()
    }
}

/// A channel of a station alone.
pub enum StationChannel<K> {
    /// A scan asks there.
    Active(ActiveChannel<K>),
    /// A scan listens there and sends nothing: only one that was heard is answered.
    Passive(PassiveChannel<K>),
}

/// A channel on which the radio does not begin to transmit.
pub struct PassiveChannel<K>(SupportedChannel<K>);

impl<K: Ieee80211Capabilities> StationChannel<K> {
    /// `channel`, as `domain` and the chip have it.
    ///
    /// # Errors
    ///
    /// Why it is none of the instance's.
    pub const fn of(domain: &RegulatoryDomain, channel: Channel) -> Result<Self, ChannelRefused> {
        match supported(domain, channel) {
            Ok(channel) => Ok(match channel.permitted().initiate() {
                Initiate::Allowed => Self::Active(ActiveChannel(channel)),
                Initiate::PassiveOnly => Self::Passive(PassiveChannel(channel)),
            }),
            Err(refused) => Err(refused),
        }
    }

    /// Each of `channels` as `domain` and the chip have it.
    ///
    /// # Errors
    ///
    /// Why the first that is refused is, or that there is none.
    pub const fn all<const N: usize>(
        domain: &RegulatoryDomain,
        channels: [Channel; N],
    ) -> Result<[Self; N], ChannelRefused> {
        each!(channels, |channel| Self::of(domain, *channel))
    }

    /// The channel as the port is tuned to it.
    pub const fn supported(self) -> SupportedChannel<K> {
        match self {
            Self::Active(ActiveChannel(channel)) | Self::Passive(PassiveChannel(channel)) => {
                channel
            }
        }
    }
}

impl<K> sealed::Sealed for BssChannel<K> {}
impl<K> sealed::Sealed for StationChannel<K> {}

impl<K: Ieee80211Capabilities> InstanceChannel for BssChannel<K> {
    type Caps = K;
    type Beacons = BeaconInterval;

    fn supported(self) -> SupportedChannel<K> {
        self.active.0
    }

    fn active(self) -> Option<ActiveChannel<K>> {
        Some(self.active)
    }
}

impl<K: Ieee80211Capabilities> InstanceChannel for StationChannel<K> {
    type Caps = K;
    type Beacons = ();

    fn supported(self) -> SupportedChannel<K> {
        Self::supported(self)
    }

    fn active(self) -> Option<ActiveChannel<K>> {
        match self {
            Self::Active(channel) => Some(channel),
            Self::Passive(_) => None,
        }
    }
}

// Written out: a derive would ask the marker itself.
macro_rules! value {
    ($($channel:ident),*) => {$(
        impl<K> Clone for $channel<K> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<K> Copy for $channel<K> {}
    )*};
}

macro_rules! compared {
    ($($channel:ident),*) => {$(
        impl<K> PartialEq for $channel<K> {
            fn eq(&self, other: &Self) -> bool {
                self.0 == other.0
            }
        }

        impl<K> Eq for $channel<K> {}

        impl<K> core::fmt::Debug for $channel<K> {
            fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                formatter.debug_tuple(stringify!($channel)).field(&self.0).finish()
            }
        }
    )*};
}

value!(ActiveChannel, PassiveChannel, StationChannel, BssChannel);
compared!(ActiveChannel, PassiveChannel);

impl<K> PartialEq for StationChannel<K> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Active(one), Self::Active(other)) => one == other,
            (Self::Passive(one), Self::Passive(other)) => one == other,
            (Self::Active(_), Self::Passive(_)) | (Self::Passive(_), Self::Active(_)) => false,
        }
    }
}

impl<K> Eq for StationChannel<K> {}

impl<K> core::fmt::Debug for StationChannel<K> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Active(channel) => channel.fmt(formatter),
            Self::Passive(channel) => channel.fmt(formatter),
        }
    }
}

impl<K> PartialEq for BssChannel<K> {
    fn eq(&self, other: &Self) -> bool {
        (self.active, self.says) == (other.active, other.says)
    }
}

impl<K> Eq for BssChannel<K> {}

impl<K> core::fmt::Debug for BssChannel<K> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("BssChannel")
            .field(&self.says)
            .finish()
    }
}
