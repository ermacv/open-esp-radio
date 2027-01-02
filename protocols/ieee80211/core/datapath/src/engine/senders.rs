//! Who sends to an interface: its linked peers, by the address a frame is
//! from. An access point hears its clients, in frames to itself; a station
//! hears its access point, in frames to itself and to a group.

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    GroupPlace, Ieee80211Capabilities, InterfaceRole, KeyStays, KeyWritten, LinkCommands, Received,
    RuleIs, RxHead, RxHeader, VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::RxAgreements;
use oer_protocols_ieee80211_core_upper_mac::ccmp::{CcmpReplayFrontier, CcmpRxReplayState};
use oer_protocols_ieee80211_core_upper_mac::duplicate::RxDuplicateFilter;
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::action::ActionCategory;
use oer_protocols_ieee80211_wire::ap::PsPoll;
use oer_protocols_ieee80211_wire::block_ack::frame::parse_compressed_block_ack_request;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::{FrameControlFields, FrameProtection, ManagementSubtype};
use oer_protocols_ieee80211_wire::management::AssociationId;
use oer_protocols_ieee80211_wire::security::LinkProtection;

use super::keys::PeerKey;
use super::part::BothAddresses;
use super::{
    Carriage, Carrying, GroupKey, HeldFor, Kept, Letter, NamedBss, Readers, Retrieval, Silence,
    Sleep,
};
use crate::names::PeerOf;
use crate::plane::{AsksAgain, DataPlane, Linked, TxWindow, is_here};
use oer_protocols_ieee80211_contracts_lower_mac::RxMetadata;
use oer_protocols_ieee80211_core_upper_mac::peers::PeerTable;
use oer_protocols_ieee80211_wire::channel::Channel;

/// The linked peers of an interface, as a receive round reads them.
pub(super) struct Senders<
    'a,
    'r,
    'id,
    K,
    I,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
> {
    pub(super) at: At,
    /// The BSS that a station's receive rule names. Lent: a copy of it a round is some 500 instructions.
    pub(super) bss: Option<&'a NamedBss>,
    pub(super) plane: &'a mut DataPlane<'r, K, Kept<Pace>, I, COUNT>,
    pub(super) keys: &'a mut PeerTable<[Occupied<'r, PeerKey<'id, I>>; COUNT], COUNT>,
    pub(super) groups: &'a mut [Occupied<'r, GroupPlace<'id, I, GroupKey>>; GROUPS],
}

/// What becomes of the data that a peer sends while its link is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HeldData {
    /// It is refused.
    Refused,
    /// A client's first is kept: its EAPOL came then.
    Kept(Instant),
    /// The access point's first to the station alone opens the link: it has our Message 4.
    Opens,
}

impl HeldData {
    /// Without a key anybody could send it.
    fn of<I: InterfaceRole>(carriage: Carriage, protection: LinkProtection) -> Self {
        match (carriage, I::ROLE, protection) {
            (
                Carriage::Held {
                    waits: HeldFor::Came(came),
                    ..
                },
                VifRole::AccessPoint,
                LinkProtection::Ccmp,
            ) => Self::Kept(came),
            (
                Carriage::Held {
                    waits: HeldFor::Went,
                    ..
                },
                VifRole::Station,
                LinkProtection::Ccmp,
            ) => Self::Opens,
            (Carriage::Carrying | Carriage::Held { .. }, ..) => Self::Refused,
        }
    }
}

/// Who a received frame is from, as its link says.
pub(super) struct RxPeer<I, const COUNT: usize> {
    /// The peer.
    pub(super) peer: PeerOf<I, COUNT>,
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
    /// What becomes of its data while its link is held.
    pub(super) held: HeldData,
    /// Whether its receive agreements are admitted: a QoS link's are.
    pub(super) agreements: RxAgreements,
}

impl<I, const COUNT: usize> Clone for RxPeer<I, COUNT> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<I, const COUNT: usize> Copy for RxPeer<I, COUNT> {}

/// The sender of a received frame, with what its link and its keys remember
/// of the frames before it.
pub(super) struct Sender<'s, 'r, 'id, I, const COUNT: usize, const GROUPS: usize> {
    pub(super) from: RxPeer<I, COUNT>,
    accepted: &'s mut RxDuplicateFilter,
    /// When a frame of it was last verified.
    pub(super) verified: &'s mut Instant,
    carriage: &'s mut Carriage,
    /// From when on its link's data goes.
    let_go: &'s mut Instant,
    /// The windows of our agreements with it.
    windows: &'s mut [Option<TxWindow>; 8],
    pairwise: &'s mut PeerKey<'id, I>,
    groups: &'s mut [Occupied<'r, GroupPlace<'id, I, GroupKey>>; GROUPS],
}

/// What the checks of a frame are made against.
pub(super) struct Checks<'a> {
    /// The receive frontiers of the key a protected frame names; none when
    /// no such key is installed.
    pub(super) key: Option<&'a mut CcmpRxReplayState>,
    /// The last frame accepted in each sequence space.
    pub(super) accepted: &'a mut RxDuplicateFilter,
}

/// Whether a frame opened its sender's link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Opens {
    Yes,
    No,
}

/// The key a protected frame's address and CCMP header name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum KeyName {
    /// The peer's pairwise key.
    Pairwise,
    /// The group key of this ID.
    Group(GroupKeyId),
}

impl<'id, I: InterfaceRole, const COUNT: usize, const GROUPS: usize>
    Sender<'_, '_, 'id, I, COUNT, GROUPS>
{
    /// A frame came under the group key of `key_id`: those installed before it are removed. The
    /// access point sends under this one now, and under theirs who left the network may (IEEE Std
    /// 802.11-2024, 12.6.19).
    pub(super) fn group_heard(&mut self, key_id: GroupKeyId, port: &mut impl LinkCommands<'id>) {
        let mut keys = self.groups.iter().filter_map(|group| group.live());
        let Some(heard) = keys.find(|key| key.key_id == key_id) else {
            return;
        };
        let newer = heard.newer;
        for group in self.groups.iter_mut() {
            let leaves = |key: &mut GroupKey| {
                if key.newer > newer {
                    KeyStays::Leaves
                } else {
                    KeyStays::Stays
                }
            };
            let _: Option<KeyWritten> = group.remove(port, leaves);
        }
    }

    /// A frame of it was taken, `under` its key or on an open link: it is here, and a BlockAckReq
    /// that it did not answer goes again.
    pub(super) fn is_here(&mut self, under: Option<KeyName>) -> AsksAgain {
        match (under, self.from.protection) {
            (Some(KeyName::Pairwise), _) | (None, LinkProtection::Open) => is_here(self.windows),
            // EAPOL in the clear on a protected link anybody sends, and a group's frame is of any
            // peer.
            (Some(KeyName::Group(_)) | None, _) => AsksAgain::No,
        }
    }

    /// A frame of it was taken, `under` its key: whether that opens the link, whose data goes from `now`
    /// on.
    pub(super) fn opens(&mut self, under: Option<KeyName>, now: Instant) -> Opens {
        match (under, self.from.held) {
            (Some(KeyName::Pairwise), HeldData::Opens) => {
                *self.carriage = Carriage::Carrying;
                *self.let_go = now;
                self.from.carrying = Carrying::Carrying;
                self.from.held = HeldData::Refused;
                Opens::Yes
            }
            (Some(KeyName::Pairwise | KeyName::Group(_)) | None, _) => Opens::No,
        }
    }

    /// Whether a frame of `header` is of it to this interface too: what [`Senders::of`] finds of it is this.
    pub(super) fn sent(&self, header: &RxHeader) -> bool {
        header.transmitter == self.from.address.get() && header.receiver == self.from.own
    }

    /// EAPOL of it came, for its controller.
    pub(super) fn eapol_came(&mut self, now: Instant) {
        self.carriage.eapol_came(now);
        // A frame behind it goes by what the link is from here on.
        self.from.held = HeldData::of::<I>(*self.carriage, self.from.protection);
    }

    /// The frontier of its protected management frames; none without a key.
    pub(super) const fn management(&mut self) -> Option<&mut CcmpReplayFrontier> {
        self.pairwise.management()
    }

    /// What is remembered, for a frame `under` a key.
    pub(super) fn checks(&mut self, under: Option<KeyName>) -> Checks<'_> {
        let key = match under {
            None => None,
            Some(KeyName::Pairwise) => self.pairwise.received(),
            Some(KeyName::Group(key_id)) => self
                .groups
                .iter_mut()
                .filter_map(|group| group.live_mut())
                .find(|key| key.key_id == key_id)
                .map(|key| &mut key.receive),
        };
        Checks {
            key,
            accepted: self.accepted,
        }
    }
}

/// The own addresses of an installation's interfaces.
#[derive(Clone, Copy)]
pub enum OwnAddresses {
    /// Of an interface alone, of this role.
    One(VifRole, IndividualAddress),
    Both(BothAddresses),
}

impl OwnAddresses {
    /// The address of the interface of `role`; `None`: there is none.
    pub(super) fn of(self, role: VifRole) -> Option<IndividualAddress> {
        match (self, role) {
            (Self::One(of, own), role) => (of == role).then_some(own),
            (Self::Both(both), VifRole::Station) => Some(both.station()),
            (Self::Both(both), VifRole::AccessPoint) => Some(both.access_point()),
        }
    }

    /// Whose the frame of `view` is: the one place that says it, once a unit. The hardware
    /// does not say it of a frame that a radio of two interfaces received; the header does.
    /// `None`: nobody's.
    ///
    /// - Data goes by its direction, from the DS to a station and to the DS to an access
    ///   point (IEEE Std 802.11-2024, 9.2.4.1.4), so what a device that is our access point
    ///   and our client at once sends is told apart.
    /// - A management frame to a group is of the BSS its Address 3 names (9.3.3.1), and
    ///   speaks to the stations else. A Beacon speaks to stations whatever BSS it is of. A
    ///   Probe Request asks the access points, ours unless it names another (11.1.4.3.4).
    /// - One to somebody else is the station's to overhear: who scans takes every Beacon and
    ///   Probe Response, whoever they are for (11.1.4.3.2, g) and j)). The station's receive
    ///   rule says whether the port gives one.
    /// - A Public Action to a group without a BSS speaks to every receiver (9.3.3.1), so to both
    ///   interfaces.
    /// - What says that it was sent by us was not.
    pub(super) fn whose<M>(self, view: &Received<'_, M>) -> Option<Readers> {
        let is = |role, address| self.of(role).is_some_and(|own| own.get() == address);
        let station = |address| is(VifRole::Station, address);
        let access_point = |address| is(VifRole::AccessPoint, address);
        let ours = |address| {
            if station(address) {
                Some(VifRole::Station)
            } else if access_point(address) {
                Some(VifRole::AccessPoint)
            } else {
                None
            }
        };
        let header = match view.head {
            RxHead::Frame(header) => header,
            // An access point's alone, and nobody's who says that he is we.
            RxHead::Keyless(header) => {
                let to_ours = access_point(header.receiver) && header.control.ds() == 1;
                return (to_ours && ours(header.transmitter).is_none())
                    .then_some(Readers::One(VifRole::AccessPoint));
            }
            RxHead::Control(_) => {
                let polled =
                    PsPoll::parse(view.bytes).map(|poll| (poll.receiver, poll.transmitter));
                let (receiver, transmitter) = polled.or_else(|| {
                    parse_compressed_block_ack_request(view.bytes)
                        .map(|request| (request.receiver, request.transmitter))
                })?;
                return ours(receiver)
                    .filter(|_| ours(transmitter).is_none())
                    .map(Readers::One);
            }
        };
        if ours(header.transmitter).is_some() {
            return None;
        }
        let group = |address: Eui48| IndividualAddress::new(address).is_none();
        let to_group = group(header.receiver);
        let role = if header.control.is_data() {
            match header.control.ds() {
                2 if to_group || station(header.receiver) => VifRole::Station,
                1 if access_point(header.receiver) => VifRole::AccessPoint,
                _ => return None,
            }
        } else if !header.control.is_management_frame() {
            return None;
        } else if !to_group {
            ours(header.receiver).unwrap_or(VifRole::Station)
        } else {
            let of_ours = access_point(header.address3);
            match header.control.management_subtype() {
                ManagementSubtype::ProbeRequest if of_ours || group(header.address3) => {
                    VifRole::AccessPoint
                }
                ManagementSubtype::ProbeRequest => return None,
                ManagementSubtype::Beacon => VifRole::Station,
                _ if of_ours => VifRole::AccessPoint,
                ManagementSubtype::Action
                    if header.address3 == Eui48::BROADCAST && is_public(header, view.bytes) =>
                {
                    return Some(match self {
                        Self::One(role, _) => Readers::One(role),
                        Self::Both(_) => Readers::Both,
                    });
                }
                _ => VifRole::Station,
            }
        };
        self.of(role).map(|_| Readers::One(role))
    }
}

/// Whether the Action frame of `header` in `octets` is a Public one, which goes in the open.
fn is_public(header: &RxHeader, octets: &[u8]) -> bool {
    octets
        .get(usize::from(header.body))
        .is_some_and(|category| ActionCategory::new(*category) == ActionCategory::PUBLIC)
}

/// An interface at its own address, as a round reads it.
#[derive(Clone, Copy)]
pub(super) struct At {
    pub(super) own: IndividualAddress,
    /// What that rule is, which says how the interface's links are protected.
    pub(super) rule: RuleIs,
}

impl At {
    /// The interface's own address.
    pub(super) const fn own(self) -> Eui48 {
        self.own.get()
    }

    /// Whether a data frame to `receiver` is one to an interface of role `I`: to its own
    /// address, and to a station also a group's.
    pub(super) fn addressed<I: InterfaceRole>(self, receiver: Eui48) -> bool {
        receiver == self.own()
            || match I::ROLE {
                VifRole::Station => IndividualAddress::new(receiver).is_none(),
                VifRole::AccessPoint => false,
            }
    }
}

/// Who `linked`, at `peer` of the interface at `own`, is.
fn rx_peer<I: InterfaceRole, Pace: RateControl, const COUNT: usize>(
    peer: PeerOf<I, COUNT>,
    linked: &Linked<Kept<Pace>>,
    at: At,
) -> Option<RxPeer<I, COUNT>> {
    let link = &linked.link;
    let protection = at.rule.protection();
    Some(RxPeer {
        peer,
        address: IndividualAddress::new(link.ends.receiver())?,
        own: at.own(),
        protection,
        management: link.management,
        carrying: linked.kept.carriage.is(),
        held: HeldData::of::<I>(linked.kept.carriage, protection),
        agreements: match link.ends.peer_qos() {
            PeerQos::Qos => RxAgreements::Admitted,
            PeerQos::NonQos => RxAgreements::Declined,
        },
    })
}

impl<'r, 'id, K, I, Pace: RateControl, const COUNT: usize, const GROUPS: usize>
    Senders<'_, 'r, 'id, K, I, Pace, COUNT, GROUPS>
where
    K: Ieee80211Capabilities,
    I: InterfaceRole,
{
    /// Who sent a frame from `transmitter` to `receiver`; `None` for a frame
    /// of no link of ours, or to somebody else.
    pub(super) fn of(
        &mut self,
        receiver: Eui48,
        transmitter: Eui48,
    ) -> Option<Sender<'_, 'r, 'id, I, COUNT, GROUPS>> {
        #[cfg(test)]
        super::tests::receive::LOOKED_UP.with(|times| times.set(times.get().wrapping_add(1)));
        let at = self.at;
        if !self.at.addressed::<I>(receiver) {
            return None;
        }
        let (peer, linked) = self.plane.at_mut(transmitter)?;
        Some(Sender {
            from: rx_peer(peer, linked, at)?,
            accepted: &mut linked.kept.accepted,
            verified: &mut linked.kept.verified,
            carriage: &mut linked.kept.carriage,
            let_go: &mut linked.let_go,
            windows: &mut linked.link.windows,
            pairwise: &mut *self.keys.change(peer.index()),
            groups: self.groups,
        })
    }

    /// Nothing, or that `address` has no link.
    fn stranger(&mut self, address: Eui48) -> Option<Hears> {
        match self.plane.at_mut(address) {
            Some(_) => None,
            None => IndividualAddress::new(address).map(Hears::Stranger),
        }
    }

    /// What a frame says of its sender, beside its own way: of a client where it is, and of a station's
    /// access point that it is on the channel `on`, where the port stands.
    pub(super) fn heard<M: RxMetadata>(
        &mut self,
        view: &Received<'_, M>,
        on: Channel,
        now: Instant,
    ) -> Option<Hears> {
        if I::ROLE == VifRole::Station {
            let (_, linked) = self.plane.at_mut(view.head.header()?.transmitter)?;
            // One that came before the move says nothing of the new channel.
            let here = on.carries(view.meta.common().channel);
            return (here && linked.is_over(Silence::Unheard, now)).then_some(Hears::Goes);
        }
        let own = self.at.own();
        let header = match view.head {
            RxHead::Frame(header) => header,
            // In the name of one that has a link it says nothing: it may be forged, or the first under a key that is
            // not installed yet.
            RxHead::Keyless(header) => return self.stranger(header.transmitter),
            RxHead::Control(_) => {
                let Some(poll) = PsPoll::parse(view.bytes).filter(|poll| poll.receiver == own)
                else {
                    return parse_compressed_block_ack_request(view.bytes)
                        .filter(|request| request.receiver == own)
                        .and_then(|request| self.stranger(request.transmitter));
                };
                return match self.plane.at_mut(poll.transmitter) {
                    Some((peer, linked)) => {
                        linked.kept.heard = now;
                        // SOURCE(esp32s31): pinned `libnet80211.a[ieee80211_hostap.o]::
                        // hostap_recv_ctl` +0x6e..+0xc6: a poll by another identifier is
                        // ignored.
                        let its = AssociationId::of_place(peer.index().widen());
                        (poll.association == its).then(|| {
                            linked.polled(now);
                            Hears::Goes
                        })
                    }
                    None => IndividualAddress::new(poll.transmitter).map(Hears::Stranger),
                };
            }
        };
        let data = header.control.is_data();
        // A data frame to an access point is To DS (IEEE Std 802.11-2024,
        // 9.2.4.1.4); a management frame has neither bit.
        if header.receiver != own || header.control.ds() != u16::from(data) {
            return None;
        }
        let Some((_, linked)) = self.plane.at_mut(header.transmitter) else {
            return IndividualAddress::new(header.transmitter)
                .filter(|_| data)
                .map(Hears::Stranger);
        };
        linked.kept.heard = now;
        // It holds from the end of a frame exchange on: not while more
        // fragments follow (IEEE Std 802.11-2024, 11.2.3.2). In a management
        // frame to an access point that its sender is not associated with the
        // bit is reserved (9.2.4.1.7), and who asks to join says that it is not.
        if header.control.more_fragments() || asks_to_join(header.control.fields()) {
            if asks_to_join(header.control.fields()) {
                linked.kept.asks_to_join();
            }
            return None;
        }
        match (
            header.control.fields().power_management(),
            linked.kept.sleep,
        ) {
            (true, Sleep::Awake) => {
                linked.kept.sleep = Sleep::Asleep {
                    since: now,
                    poll: Retrieval::Nothing,
                    letter: Letter::Nothing,
                };
                None
            }
            (false, Sleep::Asleep { .. }) => {
                linked.kept.sleep = Sleep::Awake;
                linked.goes_from(now);
                Some(Hears::Goes)
            }
            (true, Sleep::Asleep { .. }) => {
                linked.kept.sleeps_on();
                None
            }
            (false, Sleep::Awake) => None,
        }
    }
}

/// What a frame says of its sender beside its own way.
pub(super) enum Hears {
    /// It woke, or polled, or our access point is where the station went: something may go.
    Goes,
    /// Data, a PS-Poll or a BlockAckReq came from an address that has no link.
    Stranger(IndividualAddress),
}

/// Whether a frame asks an access point to take its sender in: an Authentication, an Association
/// Request or a Reassociation Request.
const fn asks_to_join(control: FrameControlFields) -> bool {
    control.is_management(ManagementSubtype::Authentication)
        || control.is_management(ManagementSubtype::AssociationRequest)
        || control.is_management(ManagementSubtype::ReassociationRequest)
}
