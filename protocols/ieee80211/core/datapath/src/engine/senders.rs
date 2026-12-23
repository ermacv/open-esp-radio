//! Who sends to an interface: its linked peers, by the address a frame is
//! from. An access point hears its clients, in frames to itself; a station
//! hears its access point, in frames to itself and to a group.

use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    GroupPlace, Ieee80211Capabilities, InterfaceRole, Received, RxHead, VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::RxAgreements;
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState;
use oer_protocols_ieee80211_core_upper_mac::duplicate::RxDuplicateFilter;
use oer_protocols_ieee80211_wire::ap::PsPoll;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::security::LinkProtection;

use super::keys::PeerKey;
use super::{Carrying, ClientEvent, Data, GroupKey, Kept, Peer, PowerTold, StaPowerManagement};
use crate::plane::{DataPlane, Linked};

/// The linked peers of an interface, as a receive round reads them.
pub(super) struct Senders<'a, 'id, K, L, I, const PEERS: usize, const GROUPS: usize> {
    pub(super) data: Data,
    pub(super) plane: &'a mut DataPlane<K, L, Kept, PEERS>,
    pub(super) keys: &'a mut [PeerKey<'id, I>; PEERS],
    pub(super) groups: &'a mut [GroupPlace<'id, I, GroupKey>; GROUPS],
}

/// Who a received frame is from, as its link says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RxPeer<const PEERS: usize> {
    /// The peer.
    pub(super) peer: Peer<PEERS>,
    /// The address its frames come from.
    pub(super) address: IndividualAddress,
    /// The interface's own address.
    pub(super) own: Eui48,
    /// Whether its data is protected.
    pub(super) protection: LinkProtection,
    /// Whether its individually addressed robust management frames are.
    pub(super) management: FrameProtection,
    /// Whether its data goes, or the controller holds the link.
    pub(super) carrying: Carrying,
    /// Whether its receive agreements are admitted: a QoS link's are.
    pub(super) agreements: RxAgreements,
}

/// The sender of a received frame, with what its link and its keys remember
/// of the frames before it.
pub(super) struct Sender<'s, 'id, I, const PEERS: usize, const GROUPS: usize> {
    pub(super) from: RxPeer<PEERS>,
    accepted: &'s mut RxDuplicateFilter,
    pairwise: &'s mut PeerKey<'id, I>,
    groups: &'s mut [GroupPlace<'id, I, GroupKey>; GROUPS],
}

/// What the checks of a frame are made against.
pub(super) struct Checks<'a> {
    /// The receive frontiers of the key a protected frame names; none when
    /// no such key is installed.
    pub(super) key: Option<&'a mut CcmpRxReplayState>,
    /// The last frame accepted in each sequence space.
    pub(super) accepted: &'a mut RxDuplicateFilter,
}

/// The key a protected frame's address and CCMP header name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum KeyName {
    /// The peer's pairwise key.
    Pairwise,
    /// The group key of this ID.
    Group(GroupKeyId),
}

impl<'id, I: InterfaceRole, const PEERS: usize, const GROUPS: usize>
    Sender<'_, 'id, I, PEERS, GROUPS>
{
    /// What is remembered, for a frame `under` a key.
    pub(super) fn checks(&mut self, under: Option<KeyName>) -> Checks<'_> {
        let key = match under {
            None => None,
            Some(KeyName::Pairwise) => self.pairwise.received(),
            Some(KeyName::Group(key_id)) => self
                .groups
                .iter_mut()
                .filter_map(GroupPlace::live_mut)
                .find(|key| key.key_id == key_id)
                .map(|key| &mut key.receive),
        };
        Checks {
            key,
            accepted: self.accepted,
        }
    }
}

/// Who `linked`, at `peer` of the interface at `own`, is.
fn rx_peer<L, const PEERS: usize>(
    peer: Peer<PEERS>,
    linked: &Linked<L, Kept>,
    own: Eui48,
) -> Option<RxPeer<PEERS>> {
    let link = &linked.link;
    Some(RxPeer {
        peer,
        address: IndividualAddress::new(link.header.receiver())?,
        own,
        protection: link.header.protection(),
        management: link.management,
        carrying: linked.kept.carriage.is(),
        agreements: match link.header.peer_qos() {
            PeerQos::Qos => RxAgreements::Admitted,
            PeerQos::NonQos => RxAgreements::Declined,
        },
    })
}

impl<'id, K, L, I, const PEERS: usize, const GROUPS: usize> Senders<'_, 'id, K, L, I, PEERS, GROUPS>
where
    K: Ieee80211Capabilities,
    I: InterfaceRole,
{
    /// The interface's own address, while its data flows: else nothing is
    /// anyone's.
    const fn own(&self) -> Option<Eui48> {
        match self.data {
            Data::Flowing(own) => Some(own.get()),
            Data::Stopped | Data::Rested => None,
        }
    }

    /// Who sent a frame from `transmitter` to `receiver`; `None` for a frame
    /// of no link of ours, or to somebody else.
    pub(super) fn of(
        &mut self,
        receiver: Eui48,
        transmitter: Eui48,
    ) -> Option<Sender<'_, 'id, I, PEERS, GROUPS>> {
        let own = self.own()?;
        let ours = receiver == own
            || match I::ROLE {
                VifRole::Station => IndividualAddress::new(receiver).is_none(),
                VifRole::AccessPoint => false,
            };
        if !ours {
            return None;
        }
        let (peer, linked) = self.plane.at_mut(transmitter)?;
        Some(Sender {
            from: rx_peer(peer, linked, own)?,
            accepted: &mut linked.kept.accepted,
            pairwise: peer.slot(self.keys),
            groups: self.groups,
        })
    }

    /// The linked `peer`, as a frame of it would say.
    pub(super) fn peer(&self, peer: Peer<PEERS>) -> Option<RxPeer<PEERS>> {
        rx_peer(peer, self.plane.linked(peer)?, self.own()?)
    }

    /// Whether the link of the peer at `transmitter` carries; `None` for one
    /// of no link of ours.
    pub(super) fn carrying(&self, transmitter: Eui48) -> Option<Carrying> {
        let (peer, _) = self.plane.at(transmitter)?;
        Some(self.plane.linked(peer)?.kept.carriage.is())
    }

    /// What a frame says of a client, beside its own way: a station has none.
    pub(super) fn heard<M>(
        &mut self,
        view: &Received<'_, M>,
        now: Instant,
    ) -> Option<ClientEvent<PEERS>> {
        if I::ROLE == VifRole::Station {
            return None;
        }
        let own = self.own()?;
        let header = match view.head {
            RxHead::Frame(header) => header,
            RxHead::Control(_) => {
                let poll = PsPoll::parse(view.bytes).filter(|poll| poll.receiver == own)?;
                return match self.plane.at_mut(poll.transmitter) {
                    Some((peer, linked)) => {
                        linked.kept.heard = now;
                        Some(ClientEvent::Polled(peer, poll.association))
                    }
                    None => IndividualAddress::new(poll.transmitter).map(ClientEvent::Stranger),
                };
            }
        };
        let data = header.control.is_data();
        // A data frame to an access point is To DS (IEEE Std 802.11-2020,
        // 9.2.4.1.4); a management frame has neither bit.
        if header.receiver != own || header.control.ds() != u16::from(data) {
            return None;
        }
        let Some((peer, linked)) = self.plane.at_mut(header.transmitter) else {
            return IndividualAddress::new(header.transmitter)
                .filter(|_| data)
                .map(ClientEvent::Stranger);
        };
        linked.kept.heard = now;
        let said = if header.control.fields().power_management() {
            StaPowerManagement::PowerSave
        } else {
            StaPowerManagement::Active
        };
        // It holds from the end of a frame exchange on: not while more
        // fragments follow (IEEE Std 802.11-2020, 11.2.3.2).
        if header.control.more_fragments() || linked.kept.told == PowerTold::Said(said) {
            return None;
        }
        linked.kept.told = PowerTold::Said(said);
        Some(ClientEvent::Power(peer, said))
    }
}
