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

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_radio_contracts_installation::ClockError;

use crate::life::{PortBase, RadioPort};
use crate::receive::ReceivePort;
use crate::{
    AggregateRate, Ieee80211Instant, InterfaceRole, MinimumSubframe, Protection, SingleRate,
    StationHe, SupportedBlockAck, TbttEvent, TxStage, TxTypes,
};

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

/// The transmit events a port sampled: its interrupt word, or none for a
/// service that a deadline asks for.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TxFacts {
    events: u32,
}

impl TxFacts {
    /// No event: the service a due deadline asks for.
    pub const DUE: Self = Self { events: 0 };

    /// The backend's sampled event word `bits`.
    pub const fn events(bits: u32) -> Self {
        Self { events: bits }
    }

    /// The event word.
    pub const fn bits(self) -> u32 {
        self.events
    }

    /// The events of both samples.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            events: self.events | other.events,
        }
    }
}

/// Whether one signal of the port came in a poll: one fact of the poll.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Signal {
    /// It did not.
    #[default]
    Quiet,
    /// It did.
    Raised,
}

impl Signal {
    /// Whether it did.
    pub const fn is_raised(self) -> bool {
        matches!(self, Self::Raised)
    }
}

/// What the port's signals held when its caller polled them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Facts {
    /// Transmit events to serve.
    pub tx: Option<TxFacts>,
    /// A TBTT of the station's schedule, served with the transmit events.
    pub tbtt: Signal,
    /// The receive ring has work for a round.
    pub rx: Signal,
    /// The port needs a stop: one indication with no payload, latched
    /// until the stop that follows (rule 6 of section 1).
    pub needs_stop: Signal,
}

impl Facts {
    /// Whether the signals held nothing.
    pub const fn is_empty(&self) -> bool {
        self.tx.is_none()
            && !self.tbtt.is_raised()
            && !self.rx.is_raised()
            && !self.needs_stop.is_raised()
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

    /// Whether the frame at `position` is in the set.
    pub const fn contains(self, position: u8) -> bool {
        position < 64 && self.0 & (1 << position) != 0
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

interface_right!(
    /// One of the interface's pairwise key places, empty.
    PairwiseSlot { index: u8 }
);
interface_right!(
    /// One of the interface's pairwise keys, installed.
    InstalledPairwise { index: u8 }
);
interface_right!(
    /// One of the interface's group key slots, empty.
    GroupSlot { index: u8 }
);
interface_right!(
    /// One of the interface's group keys, installed.
    InstalledGroup { index: u8 }
);
interface_right!(
    /// One of the interface's receive Block Ack agreements' slots, empty.
    AgreementSlot { index: u8 }
);
interface_right!(
    /// One of the interface's receive Block Ack agreements, running.
    Agreement { index: u8 }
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

macro_rules! indexed {
    ($($name:ident),*) => {$(
        impl<I> $name<'_, I> {
            /// The place's index among its interface's of its kind.
            pub const fn index(&self) -> u8 {
                self.index
            }
        }
    )*};
}
indexed!(
    PairwiseSlot,
    InstalledPairwise,
    GroupSlot,
    InstalledGroup,
    AgreementSlot,
    Agreement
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
    core::array::from_fn(|at| AgreementSlot {
        index: u8::try_from(at).unwrap_or(u8::MAX),
        brand: PhantomData,
        interface: PhantomData,
    })
}

mod layout;
pub use layout::{
    InterfaceLayout, InterfaceRights, Interfaces, Layout, LayoutRights, Member, RadioLayout,
};
mod slots;
pub use slots::{
    AgreementData, AgreementDataMut, AgreementIs, AgreementNow, AgreementPlace, ClosingGate,
    EmptyGroup, FreeAgreement, GateIs, GateNow, GroupIs, GroupNow, GroupPlace, KeyIs, KeyNow,
    KeyPlace, KeyWritten, LiveAgreement, LiveGroup, NewPairwise, OpenGate, RuleIs, RuleNow,
    RuleOff, RulePlace, RuleSet, ShutGate, TransmitGate,
};
/// A single's publication: the one transmission's rate, protection and
/// solicited response.
pub type SinglePpdu<'id, K> = TxStage<SingleRate<'id, K>>;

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
    /// The control exchange that protects the aggregate, as the upper MAC's
    /// policy decided it this publication.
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
}

/// What receives what a port's service tells: the TBTT. Every chain's end
/// is pulled ([`TxPort::settle`](crate::transmit::TxPort::settle)).
pub trait PortSink {
    /// A TBTT of the station's schedule.
    fn tbtt(&mut self, event: TbttEvent);
}

/// A port's gate and the service of its facts: the gate's place calls the
/// first three ([`TransmitGate`]); every chain's end is pulled
/// ([`TxPort::settle`](crate::transmit::TxPort::settle)).
pub trait GatePort<'id>: PortBase<'id> {
    /// Serve the transmit facts: the TBTT.
    fn serve(&mut self, facts: TxFacts, tbtt: Signal, now: Instant, sink: &mut impl PortSink);

    /// The gate was opened: from now chains go.
    fn gate_opened(&mut self, token: Sealed);

    /// Begin closing the gate: nothing new goes from now.
    fn begin_close(&mut self, token: Sealed, now: Instant);

    /// Poll the gate's closing: ready once what is on the air ended.
    fn poll_close(&mut self, token: Sealed, now: Instant, sink: &mut impl PortSink) -> Poll<()>;
}

/// The writes ordered against a link's frames: its pairwise key and its
/// agreements. Each answers at once, lent its slot's right by the slot's
/// place ([`KeyPlace`], [`AgreementPlace`]); the engine orders them
/// against what is on the air.
pub trait LinkCommands<'id>: PortBase<'id> {
    /// Install `key` for `peer` in the empty `slot`, with the association's
    /// SPP A-MSDU decision `spp`.
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        slot: &PairwiseSlot<'id, I>,
        peer: IndividualAddress,
        key: &Ccmp128Key,
        spp: Spp,
    );

    /// Remove the installed pairwise `key`.
    fn remove_pairwise<I: InterfaceRole>(&mut self, token: Sealed, key: &InstalledPairwise<'id, I>);

    /// Add the receive Block Ack `agreement` in the empty `slot`.
    fn add_agreement<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<Self::Caps>,
    );

    /// End the running receive Block Ack `agreement`.
    fn end_agreement<I: InterfaceRole>(&mut self, token: Sealed, agreement: &Agreement<'id, I>);
}

/// The writes the radio's controller asks for: group keys, an interface's
/// receive rule, values, and the radio clock's reading. Each answers at
/// once, lent its slot's right by the slot's place ([`GroupPlace`],
/// [`RulePlace`]).
pub trait ControlCommands<'id>: PortBase<'id> {
    /// A reading of the port's radio clock.
    ///
    /// # Errors
    ///
    /// The clock cannot be read now.
    fn sample_clock(&mut self) -> Result<Ieee80211Instant, ClockError>;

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

    /// Set the interface's own `address` and its receive `rule`.
    fn set_receive<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        off: &ReceiveOff<'id, I>,
        address: IndividualAddress,
        rule: &I::Receive<Self::Caps>,
    );

    /// Change the set interface's receive rule.
    fn change_receive<I: InterfaceRole>(
        &mut self,
        token: Sealed,
        receiving: &Receiving<'id, I>,
        rule: &I::Receive<Self::Caps>,
    );

    /// End the interface's receive rule: its address and its rule leave
    /// the hardware.
    fn end_receive<I: InterfaceRole>(&mut self, token: Sealed, receiving: &Receiving<'id, I>);

    /// Write values. A value written holds until the radio's stop, which
    /// leaves every value as it was before the start: the next run starts
    /// from none of the last one's.
    fn set_values(&mut self, values: ValueCommand);
}

/// What wakes the radio's level task: the port's facts and the instant
/// a call must run without one.
pub trait PortWake<'id>: PortBase<'id> {
    /// The port's facts; a fact not raised registers the waker.
    fn poll_facts(&mut self, cx: &mut Context<'_>) -> Facts;

    /// The earliest instant at which a call must run without a fact.
    fn deadline(&self) -> Option<Instant>;
}

/// The data engine's port: the gate, receive, the link's commands and the
/// transmit side's types; its transmit side is [`TxPort`](crate::TxPort)
/// over the engine's records.
pub trait DataPlanePort<'id>:
    RadioPort<'id> + GatePort<'id> + TxTypes + ReceivePort<'id> + LinkCommands<'id>
{
}

impl<'id, P: RadioPort<'id> + GatePort<'id> + TxTypes + ReceivePort<'id> + LinkCommands<'id>>
    DataPlanePort<'id> for P
{
}

/// The whole port: every part.
pub trait Port<'id>:
    RadioPort<'id>
    + PortWake<'id>
    + GatePort<'id>
    + TxTypes
    + ReceivePort<'id>
    + LinkCommands<'id>
    + ControlCommands<'id>
{
}

impl<
    'id,
    P: RadioPort<'id>
        + PortWake<'id>
        + GatePort<'id>
        + TxTypes
        + ReceivePort<'id>
        + LinkCommands<'id>
        + ControlCommands<'id>,
> Port<'id> for P
{
}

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
        assert_eq!(station.pairwise.map(|slot| slot.index()), [0]);
        assert_eq!(access_point.pairwise.map(|slot| slot.index()), [0, 1]);
        assert_eq!(access_point.groups.map(|slot| slot.index()), [0, 1]);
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
        assert!(set.contains(1) && set.contains(3));
        assert!(!set.contains(0) && !set.contains(2));
        // A position past the width is in no set.
        assert!(!FrameSet::prefix(ChainLength::constant::<64>()).contains(64));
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
    assert_not_impl_any!(crate::life::LiveRunning<'static>: Clone, Copy, Default);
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
}
