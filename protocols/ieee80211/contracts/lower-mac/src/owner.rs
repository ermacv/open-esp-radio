//! The lower-MAC port's validated values: what a caller states to a
//! port's part ([`TxPort`](crate::TxPort), [`RadioPort`](crate::RadioPort)) or a command
//! is checked here once, when it is made.
//!
//! Every refusal a caller's own state explains is a type here or in the
//! port's types (`docs/architecture.md`, "Ownership"); what the world
//! controls (the air, time, the hardware) stays a typed outcome.
//!
//! | Refusal | Form here |
//! | --- | --- |
//! | an unsupported channel | [`SupportedChannel`] |
//! | the receive rules a role may not request, a BSSID the role cannot take | [`SupportedFilter`] of the role, and the station's [`StationReceive`]; an access point's BSSID is its address |
//! | an unsupported rate | [`PortRate`], checked against the port's channel; what nothing answers and a BlockAckReq take a [`LegacyPortRate`]; a retry plan's stages take checked rates |
//! | an unsupported power | [`SupportedPower`] |
//! | a response that the rate cannot carry | the publication's sum by what answers it ([`Single`](crate::Single)) |
//! | an invalid key | [`Ccmp128Key`](oer_protocols_ieee80211_contracts_security::Ccmp128Key), [`GroupKeyId`](oer_protocols_ieee80211_wire::ccmp::GroupKeyId), an [`IndividualAddress`] peer |
//! | an invalid Block Ack agreement | [`SupportedBlockAck`], [`SupportedTid`] |
//! | an unsupported EDCA record | [`SupportedEdca`] |
//!
//! These stay the world's outcomes: hardware that rejects a key or misreads a programmed
//! agreement (a fault).
//!
//! # Capabilities
//!
//! What the hardware supports is the same for every instance of a backend
//! type, so it is an associated constant of a capabilities marker
//! ([`Ieee80211Capabilities`]); a validated value is branded by that
//! marker, minted only by its checks, and a portable core is generic over
//! the marker alone. A channel is first permitted by a regulatory domain, then
//! checked against the marker:
//!
//! ```
//! # use oer_protocols_ieee80211_contracts_lower_mac::{
//! #     Channel, ChannelWidth, Ieee80211Capabilities, RegulatedChannel, SupportedChannel,
//! # };
//! # use oer_protocols_radio_regulatory::{RegulatoryDomain, Refused};
//! fn tune<K: Ieee80211Capabilities>(
//!     domain: &RegulatoryDomain,
//!     channel: Channel,
//! ) -> Option<SupportedChannel<K>> {
//!     SupportedChannel::new(domain.permit(RegulatedChannel::new(channel)).ok()?)
//! }
//! ```
//!
//! # Compile-fail tests
//!
//! A backend that tunes to 2.4 GHz only does not tune to a 5 GHz channel:
//!
//! ```
//! # use oer_protocols_ieee80211_contracts_lower_mac::*;
//! # use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
//! # struct TwoFourOnly;
//! # impl Ieee80211Capabilities for TwoFourOnly {
//! #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//! #         bands: Band::Ghz2_4.set(),
//! #         formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
//! #         rates: RateSupport {
//! #             dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
//! #             ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
//! #             ht_max_mcs: HtMcs::new(7), ht_widths: Width::Mhz20.set(),
//! #             he_max_mcs: HeMcs::new(9),
//! #            
//! #             he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
//! #             he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
//! #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
//! #         },
//! #         ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
//! #         max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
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
//! let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
//!     .permit(RegulatedChannel::new(Channel::ghz5(36, ChannelWidth::Mhz20).unwrap()))
//!     .unwrap();
//! assert!(SupportedChannel::<TwoFourOnly>::new(permitted).is_none());
//! ```
//!
//! Its compiling twin names a channel the capabilities state:
//!
//! ```
//! # use oer_protocols_ieee80211_contracts_lower_mac::*;
//! # use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
//! # struct TwoFourOnly;
//! # impl Ieee80211Capabilities for TwoFourOnly {
//! #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
//! #         bands: Band::Ghz2_4.set(),
//! #         formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
//! #         rates: RateSupport {
//! #             dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
//! #             ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
//! #             ht_max_mcs: HtMcs::new(7), ht_widths: Width::Mhz20.set(),
//! #             he_max_mcs: HeMcs::new(9),
//! #            
//! #             he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
//! #             he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
//! #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
//! #         },
//! #         ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
//! #         max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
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
//! let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
//!     .permit(RegulatedChannel::new(Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap()))
//!     .unwrap();
//! assert!(SupportedChannel::<TwoFourOnly>::new(permitted).is_some());
//! ```
//!
//! No caller or backend mints a rate past the port's check:
//!
//! ```compile_fail,E0624
//! # use oer_protocols_ieee80211_contracts_lower_mac::{PortRate, PhyRate};
//! # use oer_protocols_ieee80211_wire::phy::LegacyRate;
//! let _ = PortRate::<()>::checked(PhyRate::Legacy(LegacyRate::Ofdm6M));
//! ```
//!
//! ```
//! # use oer_protocols_ieee80211_contracts_lower_mac::{PhyRate, PortRates};
//! # use oer_protocols_ieee80211_wire::phy::LegacyRate;
//! fn carries<'id, P: PortRates<'id>>(port: &mut P) -> bool {
//!     port.on_channel(|_, on| on.rate(PhyRate::Legacy(LegacyRate::Ofdm6M)).is_some())
//! }
//! ```

use core::marker::PhantomData;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_wire::block_ack::frame::WindowWithin;
use oer_protocols_ieee80211_wire::extensions::wmm::{WmmAcParameters, WmmParameterSet};
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory};

use crate::EdcaParameterSet;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_regulatory::Permitted;

use crate::{
    Channel, LowerMacCapabilities, PhyRate, ReceiveFilter, RegulatedChannel, TxPower, VifRole,
};

/// What a lower-MAC backend type supports, the same for every instance: the
/// brand of its validated values. It names a type of backend, and borrows nothing.
pub trait Ieee80211Capabilities: 'static {
    /// The backend's capabilities.
    const CAPS: LowerMacCapabilities;
}

/// A channel the regulatory domain permits and the capabilities `K` tune to.
pub struct SupportedChannel<K> {
    permitted: Permitted<RegulatedChannel>,
    brand: PhantomData<fn() -> K>,
}

impl<K: Ieee80211Capabilities> SupportedChannel<K> {
    /// `permitted`, when `K` tunes to its channel.
    pub const fn new(permitted: Permitted<RegulatedChannel>) -> Option<Self> {
        if K::CAPS.supports_channel(permitted.channel().channel()) {
            Some(Self {
                permitted,
                brand: PhantomData,
            })
        } else {
            None
        }
    }

    /// The channel.
    pub const fn channel(&self) -> Channel {
        self.permitted.channel().channel()
    }

    /// The channel with what the domain allows on it.
    pub const fn permitted(&self) -> Permitted<RegulatedChannel> {
        self.permitted
    }
}

impl<K> Clone for SupportedChannel<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for SupportedChannel<K> {}

impl<K> PartialEq for SupportedChannel<K> {
    fn eq(&self, other: &Self) -> bool {
        self.permitted == other.permitted
    }
}

impl<K> Eq for SupportedChannel<K> {}

impl<K> core::fmt::Debug for SupportedChannel<K> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("SupportedChannel")
            .field(&self.permitted)
            .finish()
    }
}

/// An interface role, as a type: every right of an interface carries it,
/// so a right of one interface reaches only its interface's calls. Only
/// this crate implements it: [`Station`], [`AccessPoint`].
pub trait InterfaceRole: crate::life::sealed::Sealed + 'static {
    /// The role: the hardware's selector a port reads from the type.
    const ROLE: VifRole;
    /// The role's receive rule over the capabilities `K`.
    type Receive<K>;
    /// The rule `rule` as the sum of both roles', which a port reads.
    fn receives<K>(rule: &Self::Receive<K>) -> Receives<K>;
    /// The right to the interface's own TSF, stopped; none of a station's, which follows its access
    /// point's.
    type Tsf<'id>: core::fmt::Debug;
    /// Build it, for the installation's mint alone.
    fn tsf<'id>(seal: crate::life::MintSeal) -> Self::Tsf<'id>;
}

/// An interface's receive rule, of either role ([`InterfaceRole::receives`]).
pub enum Receives<K> {
    /// A station's.
    Station(StationReceive<K>),
    /// An access point's.
    AccessPoint(crate::AccessPointReceive<K>),
}

/// The station role.
#[derive(Debug)]
pub enum Station {}

/// The access-point role.
#[derive(Debug)]
pub enum AccessPoint {}

impl crate::life::sealed::Sealed for Station {}
impl crate::life::sealed::Sealed for AccessPoint {}

impl InterfaceRole for Station {
    const ROLE: VifRole = VifRole::Station;
    type Receive<K> = StationReceive<K>;
    fn receives<K>(rule: &StationReceive<K>) -> Receives<K> {
        Receives::Station(*rule)
    }
    type Tsf<'id> = ();
    fn tsf<'id>(_seal: crate::life::MintSeal) -> Self::Tsf<'id> {}
}

impl InterfaceRole for AccessPoint {
    const ROLE: VifRole = VifRole::AccessPoint;
    type Receive<K> = crate::AccessPointReceive<K>;
    fn receives<K>(rule: &crate::AccessPointReceive<K>) -> Receives<K> {
        Receives::AccessPoint(*rule)
    }
    type Tsf<'id> = crate::TsfStopped<'id>;
    fn tsf<'id>(seal: crate::life::MintSeal) -> crate::TsfStopped<'id> {
        let crate::life::MintSeal(()) = seal;
        crate::TsfStopped {
            brand: core::marker::PhantomData,
        }
    }
}

/// Receive rules an interface of role `R` may request of `K`.
pub struct SupportedFilter<K, R> {
    filter: ReceiveFilter,
    brand: PhantomData<fn() -> (K, R)>,
}

impl<K: Ieee80211Capabilities, R: InterfaceRole> SupportedFilter<K, R> {
    /// `filter`, when `K` admits every rule of it for role `R`.
    pub const fn new(filter: ReceiveFilter) -> Option<Self> {
        if K::CAPS.receive_filters(R::ROLE).includes(filter) {
            Some(Self {
                filter,
                brand: PhantomData,
            })
        } else {
            None
        }
    }

    /// The rules.
    pub const fn get(&self) -> ReceiveFilter {
        self.filter
    }
}

impl<K, R> Clone for SupportedFilter<K, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K, R> Copy for SupportedFilter<K, R> {}

impl<K, R> core::fmt::Debug for SupportedFilter<K, R> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("SupportedFilter")
            .field(&self.filter)
            .finish()
    }
}

/// What a station receives while its rule is set: other BSSs' management
/// only (outside a BSS), or a BSS with its rules. Receiving nothing is the
/// rule's right off ([`ReceiveOff`](crate::ReceiveOff)), no value.
pub enum StationReceive<K> {
    /// Deliver beacons and Probe Responses from every BSS for scanning.
    OtherBssManagement,
    /// Apply the station's receive rules within the named BSS.
    Bss {
        /// The BSS whose group traffic and beacons the station recognizes.
        bssid: IndividualAddress,
        /// Receive rules supported for this station interface.
        filter: SupportedFilter<K, Station>,
    },
}

impl<K> Clone for StationReceive<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for StationReceive<K> {}

/// A transmit power `K` applies.
#[derive(Debug)]
pub struct SupportedPower<K> {
    power: TxPower,
    brand: PhantomData<fn() -> K>,
}

impl<K: Ieee80211Capabilities> SupportedPower<K> {
    /// `power`, when `K` applies it: its calibrated power, or a ceiling no
    /// lower than its lowest.
    pub const fn new(power: TxPower) -> Option<Self> {
        let supported = match (power, K::CAPS.tx_power_ceiling_min_dbm) {
            (TxPower::Calibrated, _) => true,
            (TxPower::MaxDbm(dbm), Some(lowest)) => dbm.get() >= lowest.get(),
            (TxPower::MaxDbm(_), None) => false,
        };
        if supported {
            Some(Self {
                power,
                brand: PhantomData,
            })
        } else {
            None
        }
    }

    /// The power.
    pub const fn get(&self) -> TxPower {
        self.power
    }
}

/// A receive Block Ack agreement within `K`'s limits.
#[derive(Debug)]
pub struct SupportedBlockAck<K> {
    peer: IndividualAddress,
    tid: Tid,
    start_sequence: SequenceNumber,
    window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow,
    brand: PhantomData<fn() -> K>,
}

impl<K> Clone for SupportedBlockAck<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for SupportedBlockAck<K> {}

/// A TID whose agreements `K` acknowledges.
pub struct SupportedTid<K>(Tid, PhantomData<fn() -> K>);

impl<K: Ieee80211Capabilities> SupportedTid<K> {
    /// `tid`, when `K` acknowledges it.
    pub const fn new(tid: Tid) -> Option<Self> {
        if tid.get() <= K::CAPS.rx_block_ack_max_tid.get() {
            Some(Self(tid, PhantomData))
        } else {
            None
        }
    }
}

impl<K: Ieee80211Capabilities> SupportedBlockAck<K> {
    /// An agreement with `peer` on `tid`, whose `window` is within `K`'s by
    /// its type.
    pub const fn new<const MOST: usize>(
        peer: IndividualAddress,
        tid: SupportedTid<K>,
        start_sequence: SequenceNumber,
        window: WindowWithin<MOST>,
    ) -> Self {
        const {
            match K::CAPS.rx_block_ack_max_window {
                Some(most) if MOST <= most.get() as usize => {}
                _ => panic!("the agreement's window is within the capabilities'"),
            }
        }
        Self {
            peer,
            tid: tid.0,
            start_sequence,
            window: window.window(),
            brand: PhantomData,
        }
    }

    /// The same agreement from `start_sequence` on.
    #[must_use]
    pub const fn starting_at(self, start_sequence: SequenceNumber) -> Self {
        Self {
            start_sequence,
            ..self
        }
    }

    /// The originator, the TID, the starting sequence and the window.
    pub const fn get(
        &self,
    ) -> (
        IndividualAddress,
        Tid,
        SequenceNumber,
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow,
    ) {
        (self.peer, self.tid, self.start_sequence, self.window)
    }
}

/// A VIF's EDCA table whose AIFSN, contention exponents and TXOP limits
/// fit `K`, with `ECWmin <= ECWmax` and each MSDU lifetime in 0..=500 TU.
/// [`Self::new`] refuses the complete table without changing any record;
/// an access point's set enters by [`Self::received`].
pub struct SupportedEdca<K> {
    parameters: EdcaParameterSet,
    brand: PhantomData<fn() -> K>,
}

impl<K> core::fmt::Debug for SupportedEdca<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("SupportedEdca")
            .field(&self.parameters)
            .finish()
    }
}

impl<K> Clone for SupportedEdca<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for SupportedEdca<K> {}

impl<K> PartialEq for SupportedEdca<K> {
    fn eq(&self, other: &Self) -> bool {
        self.parameters == other.parameters
    }
}

impl<K> Eq for SupportedEdca<K> {}

impl<K: Ieee80211Capabilities> SupportedEdca<K> {
    /// `parameters`, when `K` applies every record of it.
    pub const fn new(parameters: EdcaParameterSet) -> Option<Self> {
        const fn valid<K: Ieee80211Capabilities>(
            parameters: EdcaParameterSet,
            category: WmmAccessCategory,
        ) -> bool {
            let record = parameters.access_category(category);
            record.wmm.aifsn.get() <= K::CAPS.edca_max_aifsn.get()
                && record.wmm.ecw_max.get() <= K::CAPS.edca_max_cw_exponent.get()
                && record.wmm.txop_limit.units() <= K::CAPS.edca_max_txop_limit.units()
                && !EdcaParameterSet::DEFAULT_MSDU_LIFETIME.is_shorter_than(record.msdu_lifetime)
                && record.wmm.ecw_min.get() <= record.wmm.ecw_max.get()
        }
        if !(valid::<K>(parameters, WmmAccessCategory::BestEffort)
            && valid::<K>(parameters, WmmAccessCategory::Background)
            && valid::<K>(parameters, WmmAccessCategory::Video)
            && valid::<K>(parameters, WmmAccessCategory::Voice))
        {
            return None;
        }
        Some(Self {
            parameters,
            brand: PhantomData,
        })
    }

    /// An access point's set `received` from the air, its ECWmin and ECWmax
    /// taken as `K`'s largest exponent where they pass it, its AIFSN as 2
    /// where it is less, each MSDU's lifetime the standard's default. `None`
    /// for a set that contradicts itself (an ECWmin above its ECWmax, as
    /// received) and for an AIFSN or a TXOP limit past `K`'s.
    ///
    /// The element's field holds exponents up to 15 (IEEE Std 802.11-2020,
    /// 9.4.2.28) and the backoff's field of the hardware may hold no such
    /// count. Refusing the set would refuse the access point. Limited, the
    /// station backs off less than the access point asked, and only after
    /// failures widened its window to the limit, or from the start where
    /// ECWmin itself passes it.
    ///
    /// An AIFSN of 0 or 1 would have the station contend a slot or two before
    /// any other may. Two is the least there is for one.
    ///
    /// SOURCE: IEEE Std 802.11-2020, 9.4.2.28 (EDCA Parameter Set element:
    /// the least AIFSN) and 10.23.2.4 (of a non-AP STA); Wi-Fi Alliance WMM
    /// Specification 1.2.0, 2.2.2.
    pub const fn received(received: WmmParameterSet) -> Option<Self> {
        const fn limited<K: Ieee80211Capabilities>(exponent: U8<4>) -> U8<4> {
            if exponent.get() > K::CAPS.edca_max_cw_exponent.get() {
                K::CAPS.edca_max_cw_exponent
            } else {
                exponent
            }
        }
        const fn spaced(aifsn: U8<4>) -> U8<4> {
            const LEAST: U8<4> = U8::constant::<2>();
            if aifsn.get() < LEAST.get() {
                LEAST
            } else {
                aifsn
            }
        }
        const fn record<K: Ieee80211Capabilities>(
            received: WmmParameterSet,
            category: WmmAccessCategory,
        ) -> Option<WmmAcParameters> {
            let record = received.access_category(category);
            if record.ecw_min.get() > record.ecw_max.get() {
                return None;
            }
            Some(WmmAcParameters {
                aifsn: spaced(record.aifsn),
                ecw_min: limited::<K>(record.ecw_min),
                ecw_max: limited::<K>(record.ecw_max),
                ..record
            })
        }
        let (Some(best_effort), Some(background), Some(video), Some(voice)) = (
            record::<K>(received, WmmAccessCategory::BestEffort),
            record::<K>(received, WmmAccessCategory::Background),
            record::<K>(received, WmmAccessCategory::Video),
            record::<K>(received, WmmAccessCategory::Voice),
        ) else {
            return None;
        };
        // The records in ACI order.
        Self::new(EdcaParameterSet::from_wmm(WmmParameterSet::new(
            received.parameter_set_count,
            received.uapsd,
            [best_effort, background, video, voice],
        )))
    }

    /// The parameter set.
    pub const fn get(&self) -> EdcaParameterSet {
        self.parameters
    }

    /// The lifetime of an MSDU of `category`.
    pub const fn msdu_lifetime(
        &self,
        category: WmmAccessCategory,
    ) -> oer_portable_time_values::Duration {
        self.parameters.msdu_lifetime(category)
    }
}

/// A rate that the port's channel carries, of one call `'t`: only
/// [`OnChannel::rate`](crate::OnChannel::rate) checks it against the
/// capabilities and the channel the port runs on, and [`OnChannel::legacy`](crate::OnChannel::legacy)
/// takes one that every channel of the port carries.
///
/// The port sends a PPDU at the width the rate names, or not at all: the caller holds an
/// aggregate within its time at that width, and is not told of another.
///
/// The capabilities and the call remain in every derived rate, plan and publication. So no rate that
/// was checked on one channel goes on another, and nothing that waits keeps one.
pub struct PortRate<'t, K> {
    rate: PhyRate,
    turn: PhantomData<fn(&'t ()) -> &'t ()>,
    capabilities: PhantomData<fn(K) -> K>,
}

impl<K> Copy for PortRate<'_, K> {}
impl<K> Clone for PortRate<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> core::fmt::Debug for PortRate<'_, K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("PortRate").field(&self.rate).finish()
    }
}

impl<'t, K> PortRate<'t, K> {
    /// A rate that [`OnChannel`](crate::OnChannel) minted; nothing
    /// else does.
    pub(crate) const fn checked(rate: PhyRate) -> Self {
        Self {
            rate,
            turn: PhantomData,
            capabilities: PhantomData,
        }
    }

    /// The rate.
    pub const fn get(&self) -> PhyRate {
        self.rate
    }
}

/// A non-HT rate that the port's channel carries, of one call `'t`: that of a frame that nothing
/// answers and of a BlockAckReq ([`Single`](crate::Single)). [`OnChannel::legacy`](crate::OnChannel::legacy)
/// alone makes one.
pub struct LegacyPortRate<'t, K> {
    rate: LegacyRate,
    brand: PhantomData<PortRate<'t, K>>,
}

impl<K> Copy for LegacyPortRate<'_, K> {}
impl<K> Clone for LegacyPortRate<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> core::fmt::Debug for LegacyPortRate<'_, K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("LegacyPortRate").field(&self.rate).finish()
    }
}

impl<'t, K> LegacyPortRate<'t, K> {
    pub(crate) const fn checked(rate: LegacyRate) -> Self {
        Self {
            rate,
            brand: PhantomData,
        }
    }

    /// The rate.
    pub const fn get(&self) -> LegacyRate {
        self.rate
    }

    /// The same among the rates of every format, for a frame that an ACK answers.
    pub const fn any(self) -> PortRate<'t, K> {
        PortRate::checked(PhyRate::Legacy(self.rate))
    }
}

mod extensions;

pub use extensions::{AmpduPhy, AmpduRate, MinimumSubframe};

mod published;
pub use published::{AggregateRate, HeSu, PpduRate, SinglePhy, SingleRate};
