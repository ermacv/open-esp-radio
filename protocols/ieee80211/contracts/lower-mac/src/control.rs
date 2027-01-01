//! Settings, keys and lifecycle of the lower-MAC port.

use oer_portable_values_bounded::Set;
use oer_protocols_ieee802_wire::{Eui48, Eui48Kind};
use oer_protocols_ieee80211_wire::address::Bssid;
use oer_protocols_ieee80211_wire::frame::ManagementSubtype;
use oer_protocols_ieee80211_wire::multiple_bssid::NamedBss;

use crate::RxHead;

oer_portable_values_bounded::members! {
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

oer_portable_values_bounded::members! {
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
        /// Data frames to the interface that are sealed under a key that the port lacks, as
        /// [`RxHead::Keyless`]: what tells an access point of a client that it has lost.
        Keyless,
    }
}

impl ReceiveRule {
    /// What a station or access point needs for its own BSS.
    pub const BSS_MEMBER: ReceiveFilter = Self::OwnUnicast
        .set()
        .union(Self::OwnBssGroup.set())
        .union(Self::OwnBssBeacons.set())
        .union(Self::OwnControl.set());

    /// The rules that admit a frame of `head` for the interface at `address`, of `bss` when it is in one: what a port
    /// narrows by, whatever superset its hardware passes.
    ///
    /// A beacon is the BSS's from whoever sends the beacons of its set (IEEE Std 802.11-2024, 11.1.3.8), and a group's
    /// frame from its own access point alone. The hardware may pass those of the set's other networks too.
    #[optimize(speed)] pub fn admitting(head: &RxHead, address: Eui48, bss: Option<&NamedBss>) -> ReceiveFilter {
        let header = match head {
            RxHead::Control(_) => return Self::OwnControl.set(),
            // By no other rule: whoever asks for its own frames alone hears nothing of these.
            RxHead::Keyless(header) if header.receiver == address => return Self::Keyless.set(),
            RxHead::Keyless(_) => return ReceiveFilter::EMPTY,
            RxHead::Frame(header) => header,
        };
        let own = header.receiver == address;
        // Of a data frame from its access point the BSSID is Address 2, of every other Address 3.
        let names = |bssid: Bssid| {
            let bssid = bssid.get();
            header.address3 == bssid || header.transmitter == bssid
        };
        let mut rules = ReceiveFilter::EMPTY;
        if own {
            rules = rules.union(Self::OwnUnicast.set());
        }
        let subtype = header
            .control
            .is_management_frame()
            .then(|| header.control.management_subtype());
        match subtype {
            Some(ManagementSubtype::Beacon) => {
                rules = rules.union(Self::OtherBssManagement.set());
                if bss.is_some_and(|bss| names(bss.told_by())) {
                    rules = rules.union(Self::OwnBssBeacons.set());
                }
            }
            Some(ManagementSubtype::ProbeResponse) => {
                rules = rules.union(Self::OtherBssManagement.set());
            }
            Some(ManagementSubtype::ProbeRequest) => {
                let to_us = own || header.receiver == Eui48::BROADCAST;
                let about_us = header.address3 == address || header.address3 == Eui48::BROADCAST;
                if to_us && about_us {
                    rules = rules.union(Self::ProbeRequests.set());
                }
            }
            _ => {
                if matches!(header.receiver.kind(), Eui48Kind::Group(_))
                    && bss.is_some_and(|bss| names(bss.bssid()))
                {
                    rules = rules.union(Self::OwnBssGroup.set());
                }
            }
        }
        rules
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame whose key the port lacks is admitted by its own rule and by no other, to the interface's address
    /// alone: a station that asks for its BSS hears none, of a network beside its own neither.
    #[test]
    fn a_frame_without_a_key_has_a_rule_of_its_own() {
        let [own, bssid] = [[2, 0, 0, 0, 0, 1], [2, 0, 0, 0, 0, 2]].map(Eui48::new);
        let mut sealed = [0; 28];
        sealed[..2].copy_from_slice(&[0x08, 0x42]);
        for (receiver, expected) in [
            (own, ReceiveRule::Keyless.set()),
            (bssid, ReceiveFilter::EMPTY),
            (Eui48::BROADCAST, ReceiveFilter::EMPTY),
        ] {
            sealed[4..10].copy_from_slice(&receiver.octets());
            sealed[10..16].copy_from_slice(&bssid.octets());
            let mut head = RxHead::of(&sealed).unwrap();
            head.without_key().unwrap();
            let bss =
                NamedBss::alone(oer_protocols_ieee802_wire::IndividualAddress::new(bssid).unwrap())
                    .unwrap();
            let by = ReceiveRule::admitting(&head, own, Some(&bss));
            assert_eq!(by, expected);
            assert!(ReceiveRule::BSS_MEMBER.intersection(by).is_empty());
        }
    }
}
