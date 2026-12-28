//! An access point's group: a peer of the radio that is everybody who is associated.
//!
//! Frames to it wait in the network's storage as a client's do, and are lent buffers and take
//! their turn of the air by the same rules. What differs is of its kind:
//!
//! - **It has one queue**, best effort, and its frames go without QoS: a receiver keeps one
//!   replay counter for all of them (IEEE Std 802.11-2024, 12.5.2.4.4, b)), so of two queues
//!   the one that overtakes would have the other's frames refused.
//! - **Nobody acknowledges it.** A frame goes on the air once, at the rate of the group's link.
//!   One that the port ended before the air goes again. The group has no rate
//!   controller.
//! - **It waits while any client sleeps** ([`Goes::Ahead`]), but for one frame, which is laid
//!   ahead: no way to the network lies between the beacon and it. Its buffer is not given up for
//!   another's data.
//! - **It goes behind a DTIM beacon that announced it** (11.2.3.6, g)), before any frame of a
//!   client ([`Goes::First`]), until a frame of it says that no more follows: whoever sleeps
//!   listens no longer (11.2.3.7, e)).
//! - **Its packet number is drawn as a frame is published**, with the bit that says whether more
//!   follows. So no frame goes under the last number drawn or a lower one again: that is what
//!   Message 3 tells a client that joins ([`LinkedGroup::last_number`]).

use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Duration;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, ChainKey, GroupPlace, GroupSlot, KeyStays, KeyWritten, LegacyPortRate,
    LinkCommands, NewGroup, NotLaid, OpenGate, ReceivePort, RetryPlan, RetryStage, RuleIs, Stopped,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::protection::Widest;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::beacon::GroupTraffic;
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds};
use oer_protocols_ieee80211_wire::frame::{FrameProtection, set_more_data};
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

use super::{
    BackoffSource, DataEvent, DataLoss, EnginePort, EngineTx, FrontLength, Goes, Rest, Surrounding,
    Turn, Turns,
};
use crate::numbers::{Drawn, KeyNumbers, KeySerial};
use crate::plane::{
    AggregateRates, Air, DataPlan, Form, IntakeRefusal, Linked, NewLink, Order, PeerLink,
    PlanRates, PpduPlan, Rewritten, Starting,
};
use crate::queues::{QueueId, QueueSet};
use crate::record::{Attempt, Frame, GivenUp, Holds, LinkSerial, PacketNumberOf, withdraw_waiting};

/// The user priority of the group's one queue.
pub(super) const GROUP_TID: WmmUserPriority = WmmUserPriority::UP0;

/// A link to an access point's group, as its controller makes it.
pub struct NewGroupLink {
    /// The access point's own address.
    pub access_point: IndividualAddress,
    /// The rate each goes at, once: a basic rate, which every client receives (IEEE Std
    /// 802.11-2024, 10.6.5.4).
    pub rate: LegacyRate,
}

/// The group's peer: its link and its key.
pub struct GroupPeer<'id, const GROUPS: usize> {
    link: GroupLink,
    /// The generation of the last link made.
    generation: LinkSerial,
    /// The access point's group key slots. The first holds the key its frames go under; the
    /// others have no use yet.
    keys: [GroupPlace<'id, AccessPoint, TxKey>; GROUPS],
    /// The last installation of the key.
    last: KeySerial,
}

#[expect(
    clippy::large_enum_variant,
    reason = "there is one, which is made and read in its place"
)]
enum GroupLink {
    Unlinked,
    Linked(LinkedOn),
}

impl GroupLink {
    /// The group's data goes from `now` on.
    const fn goes_from(&mut self, now: Instant) {
        if let Self::Linked(linked) = self {
            linked.goes_from(now);
        }
    }
}

/// The linked group.
type LinkedOn = Linked<Kept>;

/// What is kept of the linked group beside its link.
struct Kept {
    rate: LegacyRate,
    window: Window,
}

/// The most frames to the group that go in one window behind a DTIM beacon, before the clients': the
/// group's share of the air, its access point's to choose.
///
/// It bounds nothing that waits: what is more than a window takes waits in the network for the next one,
/// and is bounded there as every frame is.
///
/// A full frame at 1 Mbit/s takes some 12.8 ms with its access, and a beacon interval has 102.4 ms. With a
/// DTIM in every beacon each window may be full: with four frames it takes half of the interval, with eight
/// all of it, and the clients get nothing. A faster lowest basic rate and a longer DTIM period make the
/// share less in proportion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupWindow(NonZeroU8);

impl GroupWindow {
    /// So many.
    pub const fn new(frames: NonZeroU8) -> Self {
        Self(frames)
    }

    const fn frames(self) -> u8 {
        self.0.get()
    }
}

/// Whether the group's frames go behind the last DTIM beacon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Window {
    Shut,
    /// So many frames may go in it still: what waited at the beacon is no more, and nothing
    /// follows a frame that said so.
    Open {
        left: u8,
    },
}

/// What is kept of the installed key.
struct TxKey {
    key_id: GroupKeyId,
    transmit: KeyNumbers,
    stay: Stay,
}

/// Whether the installed key leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stay {
    Stays,
    /// It is removed once no frame of the group is on the air.
    Leaves,
}

/// What the group's key place is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GroupKeyIs {
    Empty,
    Installed,
    Leaving,
}

/// The rate of the group's link, as a plan of one transmission.
struct Once<'c, K>(LegacyPortRate<'c, K>);

impl<'c, K, const PEERS: usize> PlanRates<'c, K, Kept, PEERS> for Once<'c, K> {
    fn single(&mut self, _kept: &Kept, _plan: PpduPlan<PEERS>, _widest: Widest) -> DataPlan<'c, K> {
        DataPlan::Group(RetryPlan::new(RetryStage {
            rate: self.0,
            transmissions: core::num::NonZeroU8::MIN,
        }))
    }

    fn aggregate(
        &mut self,
        _kept: &Kept,
        _plan: PpduPlan<PEERS>,
        _widest: Widest,
    ) -> Option<AggregateRates<'c, K>> {
        None
    }
}

impl<'id, const GROUPS: usize> GroupPeer<'id, GROUPS> {
    /// The group without a link, of the interface's key `slots`, in `place`.
    // Of its own, so that the frames of an engine's making do not add up in one.
    #[inline(never)]
    pub(super) fn new<'r>(
        place: &'r mut MaybeUninit<Self>,
        slots: [GroupSlot<'id, AccessPoint>; GROUPS],
    ) -> Occupied<'r, Self> {
        Occupied::fill(
            place,
            Self {
                link: GroupLink::Unlinked,
                generation: LinkSerial::BEFORE_ANY,
                keys: slots.map(GroupPlace::new),
                last: KeySerial::BEFORE_ANY,
            },
        )
    }

    const fn linked(&self) -> Option<&LinkedOn> {
        match &self.link {
            GroupLink::Linked(linked) => Some(linked),
            GroupLink::Unlinked => None,
        }
    }

    const fn linked_mut(&mut self) -> Option<&mut LinkedOn> {
        match &mut self.link {
            GroupLink::Linked(linked) => Some(linked),
            GroupLink::Unlinked => None,
        }
    }

    pub(super) fn link_of(&self) -> Option<&PeerLink> {
        self.linked().map(|linked| &linked.link)
    }

    /// Link the group as `link` says, from `now` on.
    pub(super) fn link(&mut self, link: NewGroupLink, now: Instant) {
        let NewGroupLink { access_point, rate } = link;
        self.generation = self.generation.next();
        let link = NewLink {
            data: PeerLink {
                ends: DataLinkEnds::to_group(access_point),
                retry: None,
                ht: None,
                windows: [None; 8],
                management: FrameProtection::Unprotected,
                sleeps: Duration::ZERO,
            },
            first: SequenceNumber::ZERO,
        };
        let kept = Kept {
            rate,
            window: Window::Shut,
        };
        // COPY: built here and moved into its variant, some 150 octets once a run, for the
        // audit of copies and frames.
        self.link = GroupLink::Linked(Linked::new(link, self.generation, kept, now));
    }

    /// The group's link ends: what waits of it in the port is withdrawn, and its key leaves
    /// once its last frame is off the air.
    pub(super) fn unlink<
        E: EventSink<DataEvent>,
        P,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        self.link = GroupLink::Unlinked;
        self.key_leaves();
        withdraw_waiting(port, queue, events, |_| {});
    }

    /// What of the group's data goes under the interface's `rule`, `sleeper` saying whether a client
    /// whose data goes sleeps.
    pub(super) fn goes(&self, rule: RuleIs, sleeper: Sleeper) -> Goes {
        let Some(linked) = self.linked() else {
            return Goes::Nothing;
        };
        match (rule, rule.protection()) {
            (RuleIs::Off, _) => return Goes::Nothing,
            (RuleIs::Set(_), LinkProtection::Ccmp) if self.key_is() != GroupKeyIs::Installed => {
                return Goes::Nothing;
            }
            (RuleIs::Set(_), LinkProtection::Ccmp | LinkProtection::Open) => {}
        }
        match (linked.kept.window, sleeper) {
            (Window::Open { left: 1.. }, _) => Goes::First,
            (Window::Open { left: 0 } | Window::Shut, Sleeper::None) => Goes::All,
            (Window::Open { left: 0 } | Window::Shut, Sleeper::One) => Goes::Ahead,
        }
    }

    /// What of the group's frames has not gone, for a beacon that is written; `waits` says whether any
    /// waits.
    pub(super) fn traffic(
        &self,
        rule: RuleIs,
        sleeper: Sleeper,
        waits: BufferedTraffic,
    ) -> GroupTraffic {
        if self.window() == WindowIs::Open {
            return GroupTraffic::Going;
        }
        match (self.goes(rule, sleeper), waits) {
            (Goes::Ahead, BufferedTraffic::Buffered) => GroupTraffic::Waits,
            _ => GroupTraffic::Nothing,
        }
    }

    /// Whether what a DTIM beacon announced has not all gone.
    pub(super) fn window(&self) -> WindowIs {
        match self.linked().map(|linked| linked.kept.window) {
            Some(Window::Open { .. }) => WindowIs::Open,
            Some(Window::Shut) | None => WindowIs::Shut,
        }
    }

    /// A DTIM beacon that announced the group went at `now`: so many as `window` says go behind it, at most.
    ///
    /// A frame that was on its way already may have gone behind it too, and the port does not say
    /// which went first. If it says that no more follows, it is the window's one: whoever sleeps
    /// listens no longer than to it, and what waits goes behind the next beacon.
    pub(super) fn open<P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &P,
        window: GroupWindow,
        now: Instant,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let on_its_way = port.queue(queue.list()).out.get() != 0;
        if let Some(linked) = self.linked_mut() {
            let left = match linked.kept.window {
                // So it said, of a window that is over or was none.
                Window::Shut | Window::Open { left: 0 } if on_its_way => 0,
                Window::Shut | Window::Open { .. } => window.frames(),
            };
            linked.kept.window = Window::Open { left };
            linked.goes_from(now);
        }
    }

    /// The interface rests: no beacon of it opens a window until it is back, and an open one is over.
    /// Whoever sleeps listened for what was announced until the next beacon at the most.
    pub(super) fn rests(&mut self) {
        if let Some(linked) = self.linked_mut() {
            linked.kept.window = Window::Shut;
        }
    }

    /// The window ends once its last frame is off the air and no other may go or waits;
    /// `waits` says whether one does, in the port or at the network.
    pub(super) fn end_window<P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &P,
        waits: BufferedTraffic,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        if let Some(linked) = self.linked_mut()
            && let Window::Open { left } = linked.kept.window
            && port.queue(queue.list()).out.get() == 0
            && (left == 0 || waits == BufferedTraffic::Clear)
        {
            linked.kept.window = Window::Shut;
        }
    }

    /// The frame that was published did not reach the air, and lies here again. Whoever sleeps
    /// has not heard it, so it goes in the window yet, though it was to be its last.
    pub(super) fn kept(&mut self) {
        if let Some(linked) = self.linked_mut()
            && let Window::Open { left } = &mut linked.kept.window
        {
            *left = (*left).max(1);
        }
    }

    /// The last client that slept listens, is held or left: what waited goes from `now` on.
    pub(super) const fn let_go(&mut self, now: Instant) {
        self.link.goes_from(now);
    }

    pub(super) fn may_lend<P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &P,
        rivals: &QueueSet<PEERS>,
        queue: QueueId<PEERS>,
        rule: RuleIs,
    ) -> Option<FrontLength>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        self.linked()?.may_lend(port, rivals, queue, rule).ok()
    }

    /// Lay the frame the network wrote in `room`. It has room for a packet number, which it is
    /// given as it is published.
    ///
    /// # Errors
    ///
    /// The frame is lost: the group has no link, or the frame is to one device, which the
    /// group's key would open to everybody.
    pub(super) fn lay<
        P,
        const MSDU: usize,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        own: &mut SequenceCounter,
        room: P::Room,
        payload: Length<MSDU>,
        (rule, now): (RuleIs, Instant),
    ) -> Result<(), NotLaid<IntakeRefusal>>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let GroupLink::Linked(linked) = &mut self.link else {
            return port.lay::<AccessPoint, _>(room, |_, _| Err(IntakeRefusal::NoLink));
        };
        let place = ChainKey::Group(Index::<GROUPS>::FIRST.entry(&self.keys).at());
        let number =
            |_: &DataHeaderTemplate, ethernet: &EthernetHeader| match IndividualAddress::new(
                ethernet.destination,
            ) {
                Some(_) => Err(IntakeRefusal::NotToAGroup),
                None => Ok(None),
            };
        linked.lay::<AccessPoint, _, MSDU, _, _, _>(
            port,
            own,
            room,
            payload,
            now,
            (place, rule, number),
        )
    }

    /// Publish the group's oldest frame, `more` saying whether another waits: it draws its
    /// packet number here.
    ///
    /// **What is left of the moment between.** The number is told to a client that joins from
    /// here on ([`LinkedGroup::last_number`](super::LinkedGroup::last_number)). A frame that was
    /// published and is not on the air yet is at or below that number, so the client refuses
    /// this one frame, which nobody acknowledges anyway.
    pub(super) fn attempt<E, D, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        _gate: &OpenGate<'_, 'id>,
        air: Air<'_, P::Caps>,
        (queue, rule, more): (QueueId<PEERS>, RuleIs, BufferedTraffic),
        starting: &mut Turns<'_, D>,
        events: &mut E,
    ) -> Attempt
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        let Self { link, keys, .. } = self;
        let GroupLink::Linked(linked) = link else {
            return Attempt::Waits;
        };
        // The last frame of the window says that no more follows it, and one that says so is the
        // last: whoever sleeps listens until then (IEEE Std 802.11-2024, 11.2.3.7, e)). What
        // comes behind it waits for the next DTIM beacon.
        let more = match linked.kept.window {
            Window::Open { left: 2.. } => more,
            Window::Open { .. } | Window::Shut => BufferedTraffic::Clear,
        };
        let drawn = match rule.protection() {
            LinkProtection::Open => None,
            LinkProtection::Ccmp => {
                let Some(key) = keys.iter_mut().find_map(GroupPlace::live_mut) else {
                    return Attempt::Waits;
                };
                let Ok(drawn) = key.transmit.draw(key.key_id.key_id()) else {
                    // It goes under no key any more.
                    if port.withdraw(queue.list()).is_some() {
                        report(events, || DataEvent::DataLost(DataLoss::LeftBehind));
                    }
                    return Attempt::Dropped(GivenUp::Unheard);
                };
                Some(drawn)
            }
        };
        let rewritten = linked.rewrite_head(queue, port, events, |ends, record, mpdu| {
            if let Some(Drawn { ccmp, under }) = drawn {
                ends.renumber(mpdu, ccmp);
                record.number = PacketNumberOf::Key(under);
            }
            if let Some(field) = mpdu.first_chunk_mut::<2>() {
                set_more_data(field, more);
            }
        });
        if rewritten == Rewritten::Lost {
            return Attempt::Dropped(GivenUp::Unheard);
        }
        let order = Order {
            form: Form::Alone(more),
            rule,
            key: drawn.map(|drawn| drawn.under),
        };
        let did = port.on_channel(|port, on| {
            let mut starting = Starting {
                now: starting.now,
                rates: &mut Once(on.legacy(linked.kept.rate)),
                draws: &mut *starting.draws,
            };
            linked.publish_head(port, air, queue, (order, None), &mut starting, events)
        });
        if let (Attempt::Went, Window::Open { left }) = (&did, &mut linked.kept.window) {
            *left = match more {
                BufferedTraffic::Buffered => left.saturating_sub(1),
                BufferedTraffic::Clear => 0,
            };
        }
        did
    }

    /// What a settlement reads of the link of `record`.
    pub(super) fn current(&self, record: &Frame) -> Option<Holds> {
        self.linked()?.current(GROUP_TID, record)
    }

    pub(super) fn key_is(&self) -> GroupKeyIs {
        match self.keys.iter().find_map(GroupPlace::live) {
            None => GroupKeyIs::Empty,
            Some(key) => match key.stay {
                Stay::Stays => GroupKeyIs::Installed,
                Stay::Leaves => GroupKeyIs::Leaving,
            },
        }
    }

    /// The last packet number a frame drew under the installed key; zero before the first, and
    /// without a key.
    pub(super) fn last_number(&self) -> CcmpPacketNumber {
        let key = self.keys.iter().find_map(GroupPlace::live);
        key.map_or(CcmpPacketNumber::ZERO, |key| key.transmit.last())
    }

    /// The place of the key, by what it is.
    pub(super) fn key_now(&mut self) -> GroupTxKeyPlace<'_, 'id> {
        let place = Index::<GROUPS>::FIRST.slot(&mut self.keys);
        match place.live().map(|key| key.stay) {
            None => GroupTxKeyPlace::Empty(EmptyGroupTxKey {
                place,
                last: &mut self.last,
                link: &mut self.link,
            }),
            Some(Stay::Leaves) => GroupTxKeyPlace::Leaving,
            Some(Stay::Stays) => GroupTxKeyPlace::Installed(InstalledGroupTxKey { place }),
        }
    }

    /// The installed key leaves, once no frame of the group is on the air.
    pub(super) fn key_leaves(&mut self) {
        if let Some(key) = self.keys.iter_mut().find_map(GroupPlace::live_mut) {
            key.stay = Stay::Leaves;
        }
    }

    /// Remove the key that leaves, the group's air being quiet: whether one did.
    pub(super) fn write_key<P>(&mut self, port: &mut P) -> Option<KeyWritten>
    where
        P: LinkCommands<'id>,
    {
        let stays = |key: &mut TxKey| match key.stay {
            Stay::Stays => KeyStays::Stays,
            Stay::Leaves => KeyStays::Leaves,
        };
        self.keys
            .iter_mut()
            .find_map(|place| place.remove(port, stays))
    }

    /// The radio stopped: every key's place rests empty.
    pub(super) fn rest(&mut self, stopped: &Stopped<'id>) {
        for place in &mut self.keys {
            place.rest(stopped);
        }
    }

    /// The group's state, for the search that merges equal states.
    #[cfg(test)]
    pub(super) fn key(&self) -> std::string::String {
        let key = self.keys.iter().find_map(GroupPlace::live);
        std::format!(
            "{:?} {:?}",
            key.map(|key| (key.transmit.last(), key.stay)),
            self.linked().map(|linked| linked.kept.window)
        )
    }
}

/// What the place of the group's key is now.
pub enum GroupTxKeyPlace<'a, 'id> {
    /// Empty: a key may be installed.
    Empty(EmptyGroupTxKey<'a, 'id>),
    Installed(InstalledGroupTxKey<'a, 'id>),
    /// The key leaves once the group's last frame is off the air.
    Leaving,
}

/// The handle of the group key's empty place, and of the group's link, whose data it lets go.
pub struct EmptyGroupTxKey<'a, 'id> {
    place: &'a mut GroupPlace<'id, AccessPoint, TxKey>,
    last: &'a mut KeySerial,
    link: &'a mut GroupLink,
}

impl<'id> EmptyGroupTxKey<'_, 'id> {
    /// Install `key` at once: its packet numbers begin anew. The group's data goes
    /// from now on, what was laid under the last key too, whose age counts from here; the round
    /// that sends it is owed.
    pub fn install<P: LinkCommands<'id> + ReceivePort<'id>, X: Surrounding>(
        self,
        (key_id, key): (GroupKeyId, &Ccmp128Key),
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let Self { place, last, link } = self;
        let new = || {
            *last = last.next();
            let serial = *last;
            Some(NewGroup {
                key_id,
                key,
                live: move || TxKey {
                    key_id,
                    transmit: KeyNumbers::of_new_key(serial),
                    stay: Stay::Stays,
                },
            })
        };
        // The place is empty for as long as this handle borrows it.
        let _: Option<KeyWritten> = place.write(turn.port, new, |_| KeyStays::Stays);
        link.goes_from(turn.now);
        Rest::Round
    }
}

/// The handle of the place of the group's installed key.
pub struct InstalledGroupTxKey<'a, 'id> {
    place: &'a mut GroupPlace<'id, AccessPoint, TxKey>,
}

impl InstalledGroupTxKey<'_, '_> {
    /// Remove the key, once the group's last frame is off the air: the
    /// round that may write it is owed. What is laid stays, and goes under the next key.
    pub fn remove(self) -> Rest {
        if let Some(key) = self.place.live_mut() {
            key.stay = Stay::Leaves;
        }
        Rest::Round
    }
}

/// Whether a client whose data goes sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sleeper {
    None,
    One,
}

/// Whether the group's window is open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WindowIs {
    Shut,
    Open,
}

/// The category of the group's one queue.
pub(super) const GROUP_CATEGORY: WmmAccessCategory = GROUP_TID.access_category();

/// The address the network knows the group by.
pub(super) const GROUP_ADDRESS: Eui48 = Eui48::BROADCAST;
