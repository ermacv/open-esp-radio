//! The data path (`design/port-contract-2026-11-16.md`, section 4): the
//! gate, a link's and the controller's commands, and the facts that wake
//! their caller; the frames go through the transmit side
//! ([`TxPort`](crate::TxPort)).
//!
//! No call returns an error. A call that needs a state is lent its right,
//! each a value of at most two words branded with the installation, built
//! by this crate alone and kept in its place: a slot's ([`KeyPlace`],
//! [`GroupPlace`], [`AgreementPlace`], [`RulePlace`]) and the gate's
//! ([`TransmitGate`]).

use core::marker::PhantomData;
use core::task::{Context, Poll};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_wire::qos::Tid;

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ampdu::SubframeDistance;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::network_power::NetworkPower;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::security::Spp;

use crate::life::{PortBase, PortRates, RadioPort};
use crate::receive::ReceivePort;
use crate::{
    AggregateRate, InterfaceRole, LegacyPortRate, MinimumSubframe, PhyRate, Protection, Single,
    SingleRate, SoundingReport, StationHe, SupportedBlockAck, TxTypes,
};

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

/// Whether one signal stands: a level, read by a poll that takes nothing of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Signal {
    /// It does not.
    #[default]
    Quiet,
    /// It does.
    Raised,
}

impl Signal {
    /// Whether it does.
    pub const fn is_raised(self) -> bool {
        matches!(self, Self::Raised)
    }
}

/// What the port's signals held when its caller polled them.
///
/// **Each is a level.** It stands from the moment that it has something to say until the
/// call that takes it, however often it is polled: a caller that was told and did something
/// else first is told again. And none stands that no call can take, since its reader would
/// never wait again: from an anomaly on, the place that saw it raises neither `tx` nor `rx` of
/// what it no longer gives. A chain that its queue does not let go raises no `tx`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Facts {
    /// A chain ended: the transmit side has work. It stands until a settlement
    /// ([`TxPort::settle`](crate::transmit::TxPort::settle)) finds no ended chain.
    pub tx: Signal,
    /// The receive side has work for a round ([`Round`](crate::Round)). It stands while a unit
    /// lies before the rounds and a staging place is free for it.
    ///
    /// A lent unit that came home raises it only where somebody waits for it, until a round took
    /// it: no staging place is free, and a ring that stands for want of a buffer waits for one too;
    /// or no radio runs, whose memory is waited for whole and has no other word
    /// ([`RadioPort::poll_units_home`]). One that nobody waits for raises nothing, and the next
    /// round takes it.
    ///
    /// [`RadioPort::poll_units_home`]: crate::RadioPort::poll_units_home
    pub rx: Signal,
    /// The port needs a stop: one indication with no payload. It stands until its answer: the
    /// stop is asked ([`RadioPort::stop`]), not ended, or the start in which it rose failed
    /// ([`StartFailed`](crate::StartFailed)), after which nobody asks a stop. None is raised from
    /// there to the next start: the answer is one to whatever is seen meanwhile.
    pub needs_stop: Signal,
}

impl Facts {
    /// Whether the signals held nothing.
    #[optimize(speed)] pub const fn is_empty(&self) -> bool {
        !self.tx.is_raised() && !self.rx.is_raised() && !self.needs_stop.is_raised()
    }
}

/// The most frames a chain holds: the positions a [`FrameSet`] names.
pub const CHAIN_FRAMES: usize = 64;

/// The frames of a chain: at most [`CHAIN_FRAMES`].
pub type ChainLength = Length<CHAIN_FRAMES>;

/// The frames of a chain by their positions, the first frame at bit 0.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct FrameSet(u64);

impl FrameSet {
    /// No frame.
    pub const EMPTY: Self = Self(0);

    /// The first `count` frames: every position of a whole chain.
    pub const fn prefix(count: ChainLength) -> Self {
        match count.get() {
            CHAIN_FRAMES => Self(u64::MAX),
            // Below `CHAIN_FRAMES`, the shift is within the word.
            below => Self((1_u64 << below).wrapping_sub(1)),
        }
    }

    /// The frames of the mask `bits`.
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// The mask.
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// The one frame at `position`.
    pub const fn only(position: Index<CHAIN_FRAMES>) -> Self {
        Self(1 << position.get())
    }

    /// Whether the frame at `position` is in the set.
    pub const fn contains(self, position: Index<CHAIN_FRAMES>) -> bool {
        self.0 & Self::only(position).0 != 0
    }

    /// The frames of the set.
    pub const fn len(self) -> u32 {
        self.0.count_ones()
    }

    /// The number of frames, which a byte holds: a set names at most 64.
    pub const fn count(self) -> u8 {
        Index::<65>::ones(self.0).to_u8()
    }

    /// Whether the set holds no frame.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The frames of both sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The frames of this set that are not in `other`.
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// The interface a right is of, as a type.
type Of<I> = PhantomData<fn() -> I>;

/// A right of one interface `I`: it reaches only that interface's calls.
macro_rules! interface_right {
    ($(#[$doc:meta])* $name:ident { $($field:ident: $ty:ty),* }) => {
        $(#[$doc])*
        #[must_use = "a right is the only way to the call that takes it"]
        pub struct $name<'id, I> {
            $($field: $ty,)*
            brand: Brand<'id>,
            interface: Of<I>,
        }

        impl<I> core::fmt::Debug for $name<'_, I> {
            fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                formatter
                    .debug_struct(stringify!($name))
                    .field("interface", &core::any::type_name::<I>())
                    $(.field(stringify!($field), &self.$field))*
                    .finish()
            }
        }
    };
}

/// A place among an interface's of one kind, a number of its own kind.
macro_rules! places {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        ///
        /// The mint numbers an interface's places from nought, so it is below the count of its
        /// layout ([`Layout::COUNTS`]).
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(u8);

        impl $name {
            /// The place at `index` of its interface's.
            pub const fn at<const COUNT: usize>(index: Index<COUNT>) -> Self {
                Self(index.to_u8())
            }

            /// Its number in a table of `COUNT` places, which holds the layout's.
            pub fn of<const COUNT: usize>(self) -> Index<COUNT> {
                Index::residue(usize::from(self.0))
            }

            /// Its number.
            pub const fn number(self) -> u8 {
                self.0
            }
        }
    )*};
}
places!(
    /// The place of a pairwise key.
    PairwiseAt,
    /// The place of a group key.
    GroupAt,
    /// The place of a receive agreement.
    AgreementAt,
);

interface_right!(
    /// One of the interface's pairwise key places, empty.
    PairwiseSlot { at: PairwiseAt }
);
interface_right!(
    /// One of the interface's pairwise keys, installed.
    InstalledPairwise { at: PairwiseAt }
);
interface_right!(
    /// One of the interface's group key slots, empty.
    GroupSlot { at: GroupAt }
);
interface_right!(
    /// One of the interface's group keys, installed.
    InstalledGroup { at: GroupAt }
);
interface_right!(
    /// One of the interface's receive Block Ack agreements' slots, empty.
    AgreementSlot { at: AgreementAt }
);
interface_right!(
    /// One of the interface's receive Block Ack agreements, running.
    Agreement {
        at: AgreementAt,
        tid: Tid
    }
);
interface_right!(
    /// The interface's receive rule, off: the hardware holds neither its
    /// address nor a rule of it.
    ReceiveOff {}
);
interface_right!(
    /// The interface's receive rule, set: the hardware holds its address
    /// and its rule.
    Receiving {}
);

/// The access point's TSF, stopped: the interface's own clock, by which its beacons are due.
#[must_use = "an installation right has one holder"]
#[derive(Debug)]
pub struct TsfStopped<'id> {
    pub(crate) brand: PhantomData<fn(&'id ()) -> &'id ()>,
}

/// The access point's TSF, which counts from its start.
#[must_use = "an installation right has one holder"]
#[derive(Debug)]
pub struct TsfRunning<'id> {
    pub(crate) brand: PhantomData<fn(&'id ()) -> &'id ()>,
}

macro_rules! placed {
    ($($name:ident: $at:ident),* $(,)?) => {$(
        impl<I> $name<'_, I> {
            /// Its place among its interface's of its kind.
            pub const fn at(&self) -> $at {
                self.at
            }
        }
    )*};
}
placed!(
    PairwiseSlot: PairwiseAt,
    InstalledPairwise: PairwiseAt,
    GroupSlot: GroupAt,
    InstalledGroup: GroupAt,
    AgreementSlot: AgreementAt,
    Agreement: AgreementAt,
);

impl<I> Agreement<'_, I> {
    /// The traffic identifier that it was added with.
    pub const fn tid(&self) -> Tid {
        self.tid
    }
}

/// The slots of a kind, each onto a place of its holder's.
macro_rules! onto {
    ($($name:ident: $at:ident),* $(,)?) => {$(
        impl<I> $name<'_, I> {
            /// Each of `slots` goes to one of `places`, in their order, and what `with` makes of
            /// the two is the answer. So a table with a right an element is made where it stays,
            /// an element at a time: the two are as many by their type, and nothing is left over.
            pub fn onto<P, R, const N: usize>(
                slots: [Self; N],
                places: [P; N],
                mut with: impl FnMut(P, Self) -> R,
            ) -> [R; N] {
                let at = slots.map(|slot| slot.at);
                let mut next = 0_usize;
                places.map(|place| {
                    // RIGHTS: the slots were taken by value above, and each is made again once, of
                    // its own number: `map` runs this `N` times, so `next` is a number of `at`
                    // each time, and the other arm is never taken.
                    let at = at.get(next).copied().unwrap_or($at(0));
                    next = next.wrapping_add(1);
                    let slot = Self {
                        at,
                        brand: PhantomData,
                        interface: PhantomData,
                    };
                    with(place, slot)
                })
            }
        }
    )*};
}
onto!(
    PairwiseSlot: PairwiseAt,
    GroupSlot: GroupAt,
    AgreementSlot: AgreementAt,
);

/// An interface's receive agreement slots, indexed from zero, made without
/// an installation's mint: for the tests of a core that holds them, never a
/// product build.
#[cfg(feature = "test-support")]
pub fn forge_agreement_slots<'id, I, const N: usize>() -> [AgreementSlot<'id, I>; N] {
    const {
        if N > 256 {
            panic!("an interface's agreement slots are indexed by one octet");
        }
    }
    Index::<N>::array().map(|index| AgreementSlot {
        at: AgreementAt::at(index),
        brand: PhantomData,
        interface: PhantomData,
    })
}

mod layout;
pub use layout::{
    InterfaceCounts, InterfaceLayout, InterfaceRights, Interfaces, Layout, LayoutCounts,
    LayoutRights, Member, RadioLayout,
};
mod slots;
pub use slots::{
    AgreementData, AgreementDataMut, AgreementIs, AgreementNext, AgreementPlace, AgreementWritten,
    ClosingGate, GateIs, GateNow, GroupIs, GroupPlace, KeyIs, KeyNow, KeyPlace, KeyStays,
    KeyWritten, NewGroup, NewPairwise, OpenGate, RuleIs, RuleNow, RuleOff, RulePlace, RuleSet,
    ShutGate, TransmitGate, TsfIs, TsfNow, TsfPlace, TsfRuns, TsfStands,
};
/// A single as it went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SingleWent {
    /// What answers it, and the transmission's rate.
    pub single: Single<LegacyRate, PhyRate>,
    /// The control exchange that went ahead of it.
    pub protection: Protection,
}

/// A single's publication: its one transmission by what answers it, at its rate.
pub type SinglePpdu<'id, K> = Single<LegacyPortRate<'id, K>, SingleRate<'id, K>>;

/// An aggregate's publication.
pub struct AggregatePpdu<'id, K> {
    /// The aggregate's rate.
    pub rate: AggregateRate<'id, K>,
    /// The least octets from one subframe's start to the next's, the
    /// recipient's spacing at the aggregate's rate: the aggregate's length
    /// was counted with it, and the port sends the empty delimiters it asks
    /// after every subframe but the last, counted by the same
    /// [`AmpduLength`](oer_protocols_ieee80211_wire::ampdu::AmpduLength).
    pub minimum: MinimumSubframe<K>,
}

impl<K> AggregatePpdu<'_, K> {
    /// The aggregate as it went behind `protection`, which the port keeps with its chain and tells at its end. It is no
    /// publication, and nothing makes one of it.
    pub const fn went(&self, protection: Protection) -> AggregateWent {
        AggregateWent {
            rate: self.rate.get(),
            minimum: self.minimum.distance(),
            protection,
        }
    }
}

/// An aggregate as it went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AggregateWent {
    /// Its rate.
    pub rate: PhyRate,
    /// The least octets from one subframe's start to the next's.
    pub minimum: SubframeDistance,
    /// The control exchange that protected it.
    pub protection: Protection,
}

impl<K> Clone for AggregatePpdu<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for AggregatePpdu<'_, K> {}

/// A write of values: it carries no right.
pub enum ValueCommand {
    /// Set the station's HE state.
    SetHe(StationHe),
    /// Set how the station's reports of a sounding go. It follows [`StationHe::He`], which may write
    /// some of the same anew, and stands until the next one or until [`StationHe::Off`], a
    /// [`StationHe::Color`] between them among it.
    SetSoundingReport(SoundingReport),
    /// Send at no more than the station's network lets it, whatever of this radio sends, the MAC's own answers and an access
    /// point beside the station among it: one channel has one table of powers. It only lowers what the channel is permitted,
    /// holds behind a move to another channel too, and a start has none. A radio that cannot send at so little sends at its
    /// least.
    SetPower(NetworkPower),
}

/// A port's gate, whose place alone calls it ([`TransmitGate`]). Every chain's
/// end is pulled ([`TxPort::settle`](crate::transmit::TxPort::settle)).
pub trait GatePort<'id>: PortBase<'id> {
    /// The gate was opened: from now chains go.
    fn gate_opened(&mut self, token: Sealed);

    /// Begin closing the gate: nothing new goes from now. Each chain that waits for the air is taken
    /// back: it ends as [`Withdrawn`](crate::TxOutcome::Withdrawn) at once.
    fn begin_close(&mut self, token: Sealed, now: Instant);

    /// Poll the gate's closing: ready once what is on the air ended.
    fn poll_close(&mut self, token: Sealed, now: Instant) -> Poll<()>;
}

/// The writes ordered against a link's frames: its pairwise key, the group
/// keys and its agreements. Each answers at once, lent its slot's right by the
/// slot's place ([`KeyPlace`], [`GroupPlace`], [`AgreementPlace`]); the engine
/// orders them against what is on the air.
///
/// A key written or removed takes back every chain that is ready
/// ([`TxPort::prepare`](crate::transmit::TxPort::prepare)): its frames are published anew, or not at
/// all, by the engine that knows their key.
pub trait LinkCommands<'id>: PortBase<'id> {
    /// Install `key` for `peer` in the empty `slot`. How the hardware takes the
    /// interface's protected frames is its receive rule's
    /// ([`InterfaceProtection`]).
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        slot: &PairwiseSlot<'id, I>,
        peer: IndividualAddress,
        key: &Ccmp128Key,
    );

    /// Remove the installed pairwise `key`.
    fn remove_pairwise<I: InterfaceRole>(&mut self, token: Sealed, key: &InstalledPairwise<'id, I>);

    /// Install `key` under `key_id` in the empty group `slot`.
    fn install_group<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        slot: &GroupSlot<'id, I>,
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    );

    /// Remove the installed group key.
    fn remove_group<I: InterfaceRole>(&mut self, token: Sealed, installed: &InstalledGroup<'id, I>);

    /// Add the receive Block Ack `agreement` in the empty `slot`.
    fn add_agreement<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<Self::Caps>,
    );

    /// End the running receive Block Ack `agreement`, which says its place and its traffic identifier.
    fn end_agreement<I: InterfaceRole>(&mut self, token: Sealed, agreement: &Agreement<'id, I>);
}

/// What the MAC does with the protected frames of an interface: one value for all of them,
/// set and changed with the interface's receive rule, never under a key
/// ([`ControlCommands::change_receive`]), and ended with the last of the rule and the keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InterfaceProtection {
    /// The interface's links go open: it opens no frame.
    Open,
    /// CCMP-128 with this handling of the A-MSDU-present bit, which the interface's
    /// associations share.
    ///
    /// The port opens a protected Data frame and a protected individually addressed management
    /// frame and says of each that it was verified; one whose MIC is wrong, or whose key is not
    /// there, it does not give.
    Ccmp128(Spp),
}

/// The writes the radio's controller asks for: an interface's receive rule
/// and values. Each answers at once, a rule's lent its right by its place
/// ([`RulePlace`]).
///
/// A receive rule set, changed or ended takes back every chain that is ready, as a key does
/// ([`LinkCommands`]).
pub trait ControlCommands<'id>: PortBase<'id> {
    /// Set the interface's own `address`, its receive `rule` and its `protection`.
    fn set_receive<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        off: &ReceiveOff<'id, I>,
        address: IndividualAddress,
        rule: &I::Receive<Self::Caps>,
        protection: InterfaceProtection,
    );

    /// Change the set interface's receive rule and its protection.
    ///
    /// The protection changes only while no key of the interface is installed and no sealed frame
    /// of it is laid: what a change does to a sealed chain nobody has established. The caller
    /// keeps that order; the same protection again is no change, as a background scan's rules
    /// give it.
    fn change_receive<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        receiving: &Receiving<'id, I>,
        rule: &I::Receive<Self::Caps>,
        protection: InterfaceProtection,
    );

    /// End the interface's receive rule: its address and its rule leave the hardware at once. Its
    /// protection stays for the keys that are still there and what is sealed by them: the port
    /// ends it as the interface's last key goes, or here where it holds none.
    fn end_receive<I: InterfaceRole>(&mut self, token: Sealed, receiving: &Receiving<'id, I>);

    /// Start the access point's TSF from zero, and answer the instant of that zero on the clock of
    /// the engine's own instants, read behind the write: no instant that the TSF names lies before
    /// the TSF is there. The two clocks go at one rate for as long as it runs. From now on the
    /// hardware writes the TSF into the Timestamp of each Beacon and Probe Response of the
    /// interface as it goes out.
    fn start_tsf(&mut self, token: Sealed, stopped: &TsfStopped<'id>) -> Instant;

    /// Stop it. The radio's stop does the same of one that runs.
    fn stop_tsf(&mut self, token: Sealed, running: &TsfRunning<'id>);

    /// Write values. A value written holds until the radio's stop, which
    /// leaves every value as it was before the start: the next run starts
    /// from none of the last one's.
    fn set_values(&mut self, values: ValueCommand);
}

/// What the data's level task runs for: the port's facts, and the instant at
/// which it reads them though nothing asked it to.
pub trait PortWake<'id>: PortBase<'id> {
    /// The port's facts at `now`. The poll takes nothing ([`Facts`]). As a fact that is quiet
    /// rises, the task that polled it last is asked to run again: by its waker, or, of a level's
    /// task that polls at every entry of its line, by a pend of that line, and then `cx` is not
    /// kept. What the port waits for by the clock asks nobody: its instant is [`Self::deadline`].
    fn poll_facts(&mut self, cx: &mut Context<'_>, now: Instant) -> Facts;

    /// The earliest instant at which the facts are polled though nothing woke, for what the
    /// port waits for by the clock. Polled at or after it, the port says a fact or names a later
    /// instant, or none; of a start under way the start's own poll does. No poll of the facts moves
    /// it nearer: its caller sleeps to the one it read.
    fn deadline(&self) -> Option<Instant>;
}

/// The data engine's port: the gate, receive, the link's and the
/// controller's commands and the transmit side's types; its transmit side is
/// [`TxPort`](crate::TxPort) over the engine's records. The radio's life is no part of it:
/// what the port aggregates is a constant of its capabilities, and the engine asks the life
/// nothing.
pub trait DataPlanePort<'id>:
    GatePort<'id> + TxTypes + ReceivePort<'id> + LinkCommands<'id> + ControlCommands<'id>
{
}

impl<'id, P: GatePort<'id> + TxTypes + ReceivePort<'id> + LinkCommands<'id> + ControlCommands<'id>>
    DataPlanePort<'id> for P
{
}

/// The whole port: every part.
pub trait Port<'id>: RadioPort<'id> + PortRates<'id> + PortWake<'id> + DataPlanePort<'id> {}

impl<'id, P: RadioPort<'id> + PortRates<'id> + PortWake<'id> + DataPlanePort<'id>> Port<'id> for P {}

/// The seal of a port's primitives: only this crate makes one, so a core
/// reaches them only through the contract's values that call them.
#[derive(Debug)]
pub struct Sealed(());

impl Sealed {
    pub(crate) const fn new() -> Self {
        Self(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use static_assertions::assert_not_impl_any;
    extern crate std;

    type StationOf = InterfaceLayout<crate::Station, 1, 2, 2>;
    type AccessPointOf = InterfaceLayout<crate::AccessPoint, 2, 2, 0>;
    type Both = RadioLayout<(StationOf, AccessPointOf)>;

    /// A layout's mint gives each interface's bundle.
    #[test]
    fn a_layout_gives_each_interfaces_rights() {
        let (station, access_point) = <Both as Layout>::mint::<'static>(crate::MintSeal(()));
        assert_eq!(station.pairwise.map(|slot| slot.at().number()), [0]);
        assert_eq!(access_point.pairwise.map(|slot| slot.at().number()), [0, 1]);
        assert_eq!(access_point.groups.map(|slot| slot.at().number()), [0, 1]);
    }

    #[test]
    fn a_frame_set_keeps_its_positions_through_its_operations() {
        // A prefix of every count, the whole set at the width and past it.
        assert_eq!(FrameSet::prefix(ChainLength::ZERO), FrameSet::EMPTY);
        assert_eq!(FrameSet::prefix(ChainLength::constant::<3>()).bits(), 0b111);
        assert_eq!(
            FrameSet::prefix(ChainLength::constant::<63>()).bits(),
            u64::MAX >> 1
        );
        assert_eq!(
            FrameSet::prefix(ChainLength::constant::<64>()).bits(),
            u64::MAX
        );
        let set = FrameSet::from_bits(0b1010);
        assert!(set.contains(Index::constant::<1>()) && set.contains(Index::constant::<3>()));
        assert!(!set.contains(Index::constant::<0>()) && !set.contains(Index::constant::<2>()));
        // A position past the width is in no set.
        let last = Index::constant::<63>();
        assert!(FrameSet::prefix(ChainLength::constant::<64>()).contains(last));
        assert_eq!(FrameSet::only(last).bits(), 1 << 63);
        assert_eq!(set.len(), 2);
        assert!(!set.is_empty() && FrameSet::EMPTY.is_empty());
        let other = FrameSet::from_bits(0b0110);
        assert_eq!(set.union(other).bits(), 0b1110);
        assert_eq!(set.without(other).bits(), 0b1000);
    }

    /// A set's count is its frames, up to the whole 64.
    #[test]
    fn a_frame_set_counts_its_frames() {
        assert_eq!(super::FrameSet::from_bits(0).count(), 0);
        assert_eq!(super::FrameSet::from_bits(0b1011).count(), 3);
        assert_eq!(super::FrameSet::from_bits(u64::MAX).count(), 64);
    }

    // Each right the two macros make is a position held once: one more of it
    // would give its call twice.
    assert_not_impl_any!(crate::life::Stopped<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::StopRight<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::Starting<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::Running<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::Retuning<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::RetuneFailed<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::Stopping<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::UnitsHome<'static>: Clone, Copy, Default);
    assert_not_impl_any!(crate::life::Retired<'static>: Clone, Copy, Default);
    assert_not_impl_any!(PairwiseSlot<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(InstalledPairwise<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(GroupSlot<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(InstalledGroup<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(AgreementSlot<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(Agreement<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(ReceiveOff<'static, ()>: Clone, Copy, Default);
    assert_not_impl_any!(Receiving<'static, ()>: Clone, Copy, Default);

    fn slot(at: u8) -> AgreementSlot<'static, crate::AccessPoint> {
        AgreementSlot {
            at: AgreementAt(at),
            brand: PhantomData,
            interface: PhantomData,
        }
    }

    /// Whichever slots they are and in whatever order, each goes to one place and none to two.
    #[test]
    fn each_slot_goes_onto_the_place_of_its_position() {
        let slots = [7, 0, 3].map(slot);
        let on = AgreementSlot::onto(slots, ['a', 'b', 'c'], |place, slot| {
            (place, slot.at().number())
        });
        assert_eq!(on, [('a', 7), ('b', 0), ('c', 3)]);
        let none = AgreementSlot::<crate::AccessPoint>::onto([], [], |(), slot| slot.at().number());
        assert_eq!(none, []);
    }
}
