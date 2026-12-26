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
//! - of a station and an access point together an [`ActiveChannel`]. The access point may be wherever
//!   the station is, so it follows a join by its announced move, and nothing refuses that as the
//!   instance runs. The price: such an instance does not see a network where its access point may not
//!   be.
//!
//! ```
//! # use oer_protocols_ieee80211_contracts_lower_mac::*;
//! # use oer_protocols_radio_regulatory::*;
//! # struct Chip;
//! # impl Ieee80211Capabilities for Chip {
//! #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//! #         bands: Band::Ghz2_4.set(),
//! #         formats: FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
//! #         rates: RateSupport {
//! #             dsss_cck: Support::Supported,
//! #             ofdm: Support::Supported,
//! #             ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
//! #             he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
//! #             he_dcm: Support::Unsupported,
//! #             he_ldpc: Support::Unsupported,
//! #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
//! #         },
//! #         ampdu: AmpduCapabilities::NONE,
//! #         max_mpdu_length: MpduOctets::constant::<2304>(),
//! #         tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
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
//! /// A country that lets one begin on channel 1, and on channel 13 listen alone.
//! const COUNTRY: RegulatoryDomain = {
//!     const SPANS: [FrequencySpan; 2] = [
//!         FrequencySpan::new(2_400_000, 2_460_000).unwrap(),
//!         FrequencySpan::new(2_460_000, 2_483_000).unwrap(),
//!     ];
//!     const RULES: &[Rule] = &[
//!         Rule::new(SPANS[0], 40_000, Mbm::new(2_000), oer_portable_values_bounded::Set::EMPTY),
//!         Rule::new(SPANS[1], 40_000, Mbm::new(2_000), RuleFlag::NoIr.set()),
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
//! const BOTH: [ActiveChannel<Chip>; 1] = match ActiveChannel::all(&COUNTRY, [number(1)]) {
//!     Ok(channels) => channels,
//!     Err(_) => panic!("a channel is refused"),
//! };
//! assert_eq!(BOTH[0].channel(), number(1));
//! // What is refused says why.
//! assert_eq!(ActiveChannel::<Chip>::of(&COUNTRY, number(13)), Err(ChannelRefused::ListenOnly));
//! assert_eq!(StationChannel::<Chip>::all(&COUNTRY, []), Err(ChannelRefused::Empty));
//! let wide = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap();
//! assert_eq!(ActiveChannel::<Chip>::of(&COUNTRY, wide), Err(ChannelRefused::Chip));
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
//! # struct Chip;
//! # impl Ieee80211Capabilities for Chip {
//! #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//! #         bands: Band::Ghz2_4.set(),
//! #         formats: FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
//! #         rates: RateSupport {
//! #             dsss_cck: Support::Supported,
//! #             ofdm: Support::Supported,
//! #             ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
//! #             he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
//! #             he_dcm: Support::Unsupported,
//! #             he_ldpc: Support::Unsupported,
//! #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
//! #         },
//! #         ampdu: AmpduCapabilities::NONE,
//! #         max_mpdu_length: MpduOctets::constant::<2304>(),
//! #         tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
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
//! /// A country that lets one begin on channel 1, and on channel 13 listen alone.
//! const COUNTRY: RegulatoryDomain = {
//!     const SPANS: [FrequencySpan; 2] = [
//!         FrequencySpan::new(2_400_000, 2_460_000).unwrap(),
//!         FrequencySpan::new(2_460_000, 2_483_000).unwrap(),
//!     ];
//!     const RULES: &[Rule] = &[
//!         Rule::new(SPANS[0], 40_000, Mbm::new(2_000), oer_portable_values_bounded::Set::EMPTY),
//!         Rule::new(SPANS[1], 40_000, Mbm::new(2_000), RuleFlag::NoIr.set()),
//!     ];
//!     match (Country::new(*b"XX"), RULES) {
//!         (Ok(country), rules) => match RegulatoryDomain::new(country, rules) {
//!             Ok(domain) => domain,
//!             Err(_) => panic!("rules in order"),
//!         },
//!         _ => panic!("a country"),
//!     }
//! };
//! const BOTH: [ActiveChannel<Chip>; 2] =
//!     match ActiveChannel::all(&COUNTRY, [number(1), number(13)]) {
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
//! fn for_both<K>(_: &[ActiveChannel<K>]) {}
//! fn put_together<K>(station: &[StationChannel<K>]) {
//!     for_both(station);
//! }
//! ```

use oer_protocols_radio_regulatory::{Initiate, Refused, RegulatoryDomain};

use crate::{Channel, Ieee80211Capabilities, RegulatedChannel, SupportedChannel};

/// Why a channel is none of an instance's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelRefused {
    /// The country does not permit it.
    Domain(Refused),
    /// The chip does not tune to it.
    Chip,
    /// The country lets one listen there, and not begin to transmit.
    ListenOnly,
    /// The list names none.
    Empty,
}

mod sealed {
    pub trait Sealed {}
}

/// A channel of an instance, as its roles may use it: a [`StationChannel`] of a station alone, an
/// [`ActiveChannel`] of a station and an access point together.
pub trait InstanceChannel: sealed::Sealed + Copy + Eq + core::fmt::Debug + 'static {
    /// What the chip supports.
    type Caps: Ieee80211Capabilities;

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
    match domain.permit_span(regulated, span, span.width_khz()) {
        Ok(permitted) => match SupportedChannel::new(permitted) {
            Some(channel) => Ok(channel),
            None => Err(ChannelRefused::Chip),
        },
        Err(refused) => Err(ChannelRefused::Domain(refused)),
    }
}

/// `all` of a channel type, by its own `of`: a constant is made without a trait's call.
macro_rules! all {
    () => {
        /// Each of `channels` as `domain` and the chip have it.
        ///
        /// # Errors
        ///
        /// Why the first that is refused is, or that there is none.
        pub const fn all<const N: usize>(
            domain: &RegulatoryDomain,
            channels: [Channel; N],
        ) -> Result<[Self; N], ChannelRefused> {
            let [first, ..] = channels.as_slice() else {
                return Err(ChannelRefused::Empty);
            };
            let mut made = match Self::of(domain, *first) {
                Ok(first) => [first; N],
                Err(refused) => return Err(refused),
            };
            let mut places = made.as_mut_slice();
            let mut rest = channels.as_slice();
            while let ([place, places_left @ ..], [channel, channels_left @ ..]) = (places, rest) {
                *place = match Self::of(domain, *channel) {
                    Ok(channel) => channel,
                    Err(refused) => return Err(refused),
                };
                places = places_left;
                rest = channels_left;
            }
            Ok(made)
        }
    };
}

/// A channel on which the radio may begin to transmit: an access point may be there, and a scan may ask.
/// The domain's word alone makes one.
pub struct ActiveChannel<K>(SupportedChannel<K>);

impl<K: Ieee80211Capabilities> ActiveChannel<K> {
    /// `channel`, as `domain` and the chip have it.
    ///
    /// # Errors
    ///
    /// Why the radio may not begin to transmit there.
    pub const fn of(domain: &RegulatoryDomain, channel: Channel) -> Result<Self, ChannelRefused> {
        match StationChannel::of(domain, channel) {
            Ok(StationChannel::Active(channel)) => Ok(channel),
            Ok(StationChannel::Passive(_)) => Err(ChannelRefused::ListenOnly),
            Err(refused) => Err(refused),
        }
    }

    all!();

    /// The channel as the port is tuned to it.
    pub const fn supported(self) -> SupportedChannel<K> {
        self.0
    }

    /// The channel.
    pub const fn channel(self) -> Channel {
        self.0.channel()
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

    all!();
}

impl<K> sealed::Sealed for ActiveChannel<K> {}
impl<K> sealed::Sealed for StationChannel<K> {}

impl<K: Ieee80211Capabilities> InstanceChannel for ActiveChannel<K> {
    type Caps = K;

    fn supported(self) -> SupportedChannel<K> {
        self.0
    }

    fn active(self) -> Option<ActiveChannel<K>> {
        Some(self)
    }
}

impl<K: Ieee80211Capabilities> InstanceChannel for StationChannel<K> {
    type Caps = K;

    fn supported(self) -> SupportedChannel<K> {
        match self {
            Self::Active(ActiveChannel(channel)) | Self::Passive(PassiveChannel(channel)) => {
                channel
            }
        }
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

value!(ActiveChannel, PassiveChannel, StationChannel);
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
