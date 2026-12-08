//! Settings, keys and lifecycle of the lower-MAC port.

use oer_portable_bounded::Set;

oer_portable_bounded::members! {
    /// The role of a virtual interface, which decides the frames its address
    /// filter admits and the TSF it keeps.
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum VifRole {
        /// A non-AP station: its BSSID is the access point it joined.
        Station,
        /// An access point: its BSSID is its own address.
        AccessPoint,
    }
}

/// A set of interface roles.
pub type VifRoleSet = Set<VifRole>;

oer_portable_bounded::members! {
    /// One admission rule of a receive filter.
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum ReceiveRule {
        /// Frames whose receiver address is the interface's address.
        OwnUnicast,
        /// Group-addressed frames of the interface's BSS.
        OwnBssGroup,
        /// Beacons of the interface's BSS.
        OwnBssBeacons,
        /// Beacons and Probe Responses of every BSS, as a scan needs.
        OtherBssManagement,
        /// Control frames addressed to the interface (BlockAckReq, PS-Poll).
        OwnControl,
        /// Probe Requests to the interface or broadcast, carrying its BSSID or
        /// the wildcard BSSID: what an access point answers.
        ProbeRequests,
    }
}

impl ReceiveRule {
    /// What a station or access point needs for its own BSS.
    pub const BSS_MEMBER: ReceiveFilter = Self::OwnUnicast
        .set()
        .union(Self::OwnBssGroup.set())
        .union(Self::OwnBssBeacons.set())
        .union(Self::OwnControl.set());
}

/// Which received frames the backend delivers for one interface.
///
/// The filter is a set of admission rules; a frame admitted by any rule of
/// any interface is delivered, and a frame no rule admits is not, whatever
/// superset the hardware passes. Frames addressed to the interface are
/// acknowledged by the hardware whatever the filter says about other
/// frames. The rules of [`ReceiveRule::BSS_MEMBER`] belong to a BSS: a
/// station without a BSSID can request only
/// [`ReceiveRule::OtherBssManagement`]. Receiving every frame regardless of
/// address is a monitor's, not a filter rule.
pub type ReceiveFilter = Set<ReceiveRule>;
