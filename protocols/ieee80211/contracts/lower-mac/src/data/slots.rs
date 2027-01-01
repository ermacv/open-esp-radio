//! The places of an interface's slots and of the transmit gate.
//!
//! A slot's right lies in its place for as long as the place lives: an
//! empty or installed pairwise key ([`KeyPlace`]), group key
//! ([`GroupPlace`]), receive agreement ([`AgreementPlace`]) and the receive
//! rule ([`RulePlace`]). A write to a slot is a call of the port that
//! answers at once, lent the slot's right; the place writes the successor
//! it makes. Nothing of a slot is begun and polled: the one operation of the
//! data plane that is, the gate's closing, lies in the gate's place
//! ([`TransmitGate`]).
//!
//! A place that keeps something with its state (a key's, a group key's, an agreement's) has one
//! write, whose arms its state chooses ([`KeyPlace::write`], [`GroupPlace::write`],
//! [`AgreementPlace::write`]): so nobody asks what the place is and then writes what it may not
//! be. The rule's and the gate's keep nothing and are read as a proof that borrows them
//! (`now`), and the transitions are the proof's. Every statement here that moves a right
//! is marked `RIGHTS:`.

use core::marker::PhantomData;

use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::security::LinkProtection;

use super::{
    Agreement, AgreementAt, AgreementSlot, ControlCommands, GatePort, GroupAt, GroupSlot,
    InstalledGroup, InstalledPairwise, InterfaceProtection, LinkCommands, PairwiseAt, PairwiseSlot,
    ReceiveOff, Receiving, Sealed, TsfRunning, TsfStopped,
};
use crate::life::{Retired, RoomsHome, Running, Stopped};
use crate::{InterfaceRole, SupportedBlockAck};

/// What a pairwise key's place is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyIs {
    /// Empty.
    Empty,
    /// A key is installed.
    Installed,
}

enum KeyState<'id, I, L, W> {
    Empty(PairwiseSlot<'id, I>, W),
    Installed(InstalledPairwise<'id, I>, L),
}

/// A pairwise key's place of the interface `I`: empty, with `W`, what the
/// holder keeps while it is, or its key installed, with `L`, what the holder
/// keeps of the key. What is kept begins and ends with the state it is of.
pub struct KeyPlace<'id, I, L = (), W = ()> {
    state: KeyState<'id, I, L, W>,
}

/// What the holder keeps in a pairwise key's place, by its state, lent.
pub enum KeyNow<W, L> {
    /// Empty.
    Empty(W),
    /// A key is installed.
    Installed(L),
}

/// A pairwise key to install: the peer's, lent from where it waits, and what makes in the key's
/// place the state that the holder keeps there while it is installed.
pub struct NewPairwise<'k, M> {
    /// The peer whose frames go under it.
    pub peer: IndividualAddress,
    /// The key, which the port writes from where it lies.
    pub key: &'k Ccmp128Key,
    /// Makes what the holder keeps of it.
    pub live: M,
}

/// What a write of a pairwise key's place did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyWritten {
    /// The key is installed.
    Installed,
    /// The key is removed: the place is empty.
    Removed,
}

impl<'id, I, L, W> KeyPlace<'id, I, L, W> {
    /// The place of `slot`, empty, with `kept`.
    pub const fn new(slot: PairwiseSlot<'id, I>, kept: W) -> Self {
        Self {
            state: KeyState::Empty(slot, kept),
        }
    }

    /// The place among its interface's.
    #[optimize(speed)] pub const fn at(&self) -> PairwiseAt {
        match &self.state {
            KeyState::Empty(slot, _) => slot.at,
            KeyState::Installed(installed, _) => installed.at,
        }
    }

    /// What the place is.
    pub const fn is(&self) -> KeyIs {
        match self.state {
            KeyState::Empty(..) => KeyIs::Empty,
            KeyState::Installed(..) => KeyIs::Installed,
        }
    }

    /// What the holder keeps in the place now, lent to read.
    #[optimize(speed)] pub const fn seen(&self) -> KeyNow<&W, &L> {
        match &self.state {
            KeyState::Empty(_, kept) => KeyNow::Empty(kept),
            KeyState::Installed(_, live) => KeyNow::Installed(live),
        }
    }

    /// The same, lent to change.
    pub const fn now(&mut self) -> KeyNow<&mut W, &mut L> {
        match &mut self.state {
            KeyState::Empty(_, kept) => KeyNow::Empty(kept),
            KeyState::Installed(_, live) => KeyNow::Installed(live),
        }
    }

    /// The radio stopped: its reset cleared the hardware's entry, so the
    /// place is empty, with `kept`. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>, kept: W) {
        // RIGHTS: the place's right is re-made empty from its index.
        self.state = KeyState::Empty(pairwise_slot(self.at()), kept);
    }

    /// The empty slot with what the holder kept, for the data's stop that
    /// gives its rights back.
    ///
    /// # Errors
    ///
    /// The place, as it is: a key is installed.
    pub fn into_slot(self) -> Result<(PairwiseSlot<'id, I>, W), Self> {
        match self.state {
            KeyState::Empty(slot, kept) => Ok((slot, kept)),
            installed @ KeyState::Installed(..) => Err(Self { state: installed }),
        }
    }
}

impl<'id, I: InterfaceRole, L, W> KeyPlace<'id, I, L, W> {
    /// Write what the place's state asks for: in an empty place the key that
    /// `install` lends of what is kept there; the removal of an installed key
    /// when `remove` gives, of what is kept of it, what the empty place keeps
    /// next. `None` when neither gives anything: nothing is written.
    ///
    /// The state chooses the write, so none is asked of a place that is in
    /// the other. What the empty place kept is lent to `installed` behind the write, for what of
    /// it goes elsewhere, and is dropped then.
    pub fn write<P: LinkCommands<'id>, M: FnOnce() -> L>(
        &mut self,
        port: &mut P,
        install: impl for<'k> FnOnce(&'k W) -> Option<NewPairwise<'k, M>>,
        installed: impl FnOnce(&mut W),
        remove: impl FnOnce(&mut L) -> Option<W>,
    ) -> Option<KeyWritten> {
        match &mut self.state {
            KeyState::Empty(slot, kept) => {
                let NewPairwise { peer, key, live } = install(kept)?;
                // RIGHTS: the slot is lent to the port's write and the
                // installed key, its successor, written over it.
                let at = slot.at;
                port.install_pairwise(Sealed::new(), slot, peer, key);
                installed(kept);
                self.state = KeyState::Installed(installed_pairwise(at), live());
                Some(KeyWritten::Installed)
            }
            KeyState::Installed(at, live) => {
                let kept = remove(live)?;
                // RIGHTS: the key is lent to the port's write and the empty
                // slot, its successor, written over it.
                port.remove_pairwise(Sealed::new(), at);
                self.state = KeyState::Empty(pairwise_slot(at.at), kept);
                Some(KeyWritten::Removed)
            }
        }
    }
}

/// What a group key's place is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupIs {
    /// Empty.
    Empty,
    /// A key is installed.
    Installed,
}

enum GroupState<'id, I, L> {
    Empty(GroupSlot<'id, I>),
    Installed(InstalledGroup<'id, I>, L),
}

/// A group key's place of the interface `I`: empty, or its key installed,
/// with `L`, what the holder keeps of the installed key.
pub struct GroupPlace<'id, I, L = ()> {
    state: GroupState<'id, I, L>,
}

/// A group key to install, and what makes in its place the state that the holder keeps there while
/// it is installed.
pub struct NewGroup<'k, M> {
    /// The key's ID, by which received frames name it.
    pub key_id: GroupKeyId,
    /// The key, which the port writes from where it lies.
    pub key: &'k Ccmp128Key,
    /// Makes what the holder keeps of it.
    pub live: M,
}

/// Whether an installed key leaves its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyStays {
    /// It stays: nothing is written.
    Stays,
    /// It is removed.
    Leaves,
}

impl<'id, I, L> GroupPlace<'id, I, L> {
    /// The place of `slot`, empty.
    pub const fn new(slot: GroupSlot<'id, I>) -> Self {
        Self {
            state: GroupState::Empty(slot),
        }
    }

    /// The place among its interface's.
    pub const fn at(&self) -> GroupAt {
        match &self.state {
            GroupState::Empty(slot) => slot.at,
            GroupState::Installed(installed, _) => installed.at,
        }
    }

    /// What the place is.
    pub const fn is(&self) -> GroupIs {
        match self.state {
            GroupState::Empty(_) => GroupIs::Empty,
            GroupState::Installed(..) => GroupIs::Installed,
        }
    }

    /// What the holder keeps of the installed key; none when the place is
    /// empty.
    pub const fn live(&self) -> Option<&L> {
        match &self.state {
            GroupState::Installed(_, live) => Some(live),
            GroupState::Empty(_) => None,
        }
    }

    /// The same, lent.
    pub const fn live_mut(&mut self) -> Option<&mut L> {
        match &mut self.state {
            GroupState::Installed(_, live) => Some(live),
            GroupState::Empty(_) => None,
        }
    }

    /// The radio stopped: its reset cleared the hardware's entry, so the
    /// place is empty, and what the holder kept of a key ends with it. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>) {
        // RIGHTS: the place's right is re-made empty from its index.
        self.state = GroupState::Empty(group_slot(self.at()));
    }

    /// The empty slot, for the data's stop that gives its rights back.
    ///
    /// # Errors
    ///
    /// The place, as it is: a key is installed.
    pub fn into_slot(self) -> Result<GroupSlot<'id, I>, Self> {
        match self.state {
            GroupState::Empty(slot) => Ok(slot),
            installed @ GroupState::Installed(..) => Err(Self { state: installed }),
        }
    }
}

impl<'id, I: InterfaceRole, L> GroupPlace<'id, I, L> {
    /// Remove the installed key unless `stays` says otherwise of what is kept of it, which ends with it. An
    /// empty place is left as it is.
    pub fn remove<P: LinkCommands<'id>>(
        &mut self,
        port: &mut P,
        stays: impl FnOnce(&mut L) -> KeyStays,
    ) -> Option<KeyWritten> {
        let GroupState::Installed(installed, live) = &mut self.state else {
            return None;
        };
        if stays(live) == KeyStays::Stays {
            return None;
        }
        // RIGHTS: the key is lent to the port's write and the empty
        // slot, its successor, written over it.
        let at = installed.at;
        port.remove_group(Sealed::new(), installed);
        self.state = GroupState::Empty(group_slot(at));
        Some(KeyWritten::Removed)
    }

    /// Write what the place's state asks for, as [`KeyPlace::write`]: in an empty place the key
    /// that `install` gives; the removal of an installed one when `stays` says so of what is
    /// kept of it, which ends with it.
    pub fn write<'k, P: LinkCommands<'id>, M: FnOnce() -> L>(
        &mut self,
        port: &mut P,
        install: impl FnOnce() -> Option<NewGroup<'k, M>>,
        stays: impl FnOnce(&mut L) -> KeyStays,
    ) -> Option<KeyWritten> {
        match &mut self.state {
            GroupState::Empty(slot) => {
                let NewGroup { key_id, key, live } = install()?;
                // RIGHTS: the slot is lent to the port's write and the
                // installed key, its successor, written over it.
                let at = slot.at;
                port.install_group(Sealed::new(), slot, key_id, key);
                self.state = GroupState::Installed(installed_group(at), live());
                Some(KeyWritten::Installed)
            }
            GroupState::Installed(..) => self.remove(port, stays),
        }
    }
}

/// What an interface's receive rule is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuleIs {
    /// Off: the hardware holds neither the interface's address nor a rule.
    Off,
    /// Set, with this protection of the interface's links.
    Set(InterfaceProtection),
}

impl RuleIs {
    /// How the data of the interface's links is protected: the one place that says it. Without a rule
    /// it is that of a link under CCMP that has no key, so that nothing goes and nothing that came open
    /// is taken: no rule is no open network.
    #[optimize(speed)] pub const fn protection(self) -> LinkProtection {
        match self {
            Self::Set(InterfaceProtection::Open) => LinkProtection::Open,
            Self::Off | Self::Set(InterfaceProtection::Ccmp128(_)) => LinkProtection::Ccmp,
        }
    }
}

enum RuleState<'id, I> {
    Off(ReceiveOff<'id, I>),
    Set(Receiving<'id, I>, InterfaceProtection),
}

/// The place of the interface `I`'s receive rule: off, or set.
pub struct RulePlace<'id, I> {
    state: RuleState<'id, I>,
}

/// The proof of the receive rule's place's state, borrowing the place.
pub enum RuleNow<'p, 'id, I> {
    /// Off.
    Off(RuleOff<'p, 'id, I>),
    /// Set.
    Set(RuleSet<'p, 'id, I>),
}

/// The receive rule's place, off.
pub struct RuleOff<'p, 'id, I> {
    place: &'p mut RulePlace<'id, I>,
}

/// The receive rule's place, set.
pub struct RuleSet<'p, 'id, I> {
    place: &'p mut RulePlace<'id, I>,
}

impl<'id, I> RulePlace<'id, I> {
    /// The rule's place, off.
    pub const fn new(off: ReceiveOff<'id, I>) -> Self {
        Self {
            state: RuleState::Off(off),
        }
    }

    /// What the rule is.
    #[optimize(speed)] pub const fn is(&self) -> RuleIs {
        match self.state {
            RuleState::Off(_) => RuleIs::Off,
            RuleState::Set(_, protection) => RuleIs::Set(protection),
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> RuleNow<'_, 'id, I> {
        match self.state {
            RuleState::Off(_) => RuleNow::Off(RuleOff { place: self }),
            RuleState::Set(..) => RuleNow::Set(RuleSet { place: self }),
        }
    }

    /// The radio stopped: its reset cleared the address and the rule, so
    /// the rule is off. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>) {
        // RIGHTS: the rule's right is re-made off.
        self.state = RuleState::Off(receive_off());
    }

    /// The rule, off, for the data's stop that gives its rights back.
    ///
    /// # Errors
    ///
    /// The place, as it is: the rule is set.
    pub fn into_off(self) -> Result<ReceiveOff<'id, I>, Self> {
        match self.state {
            RuleState::Off(off) => Ok(off),
            set @ RuleState::Set(..) => Err(Self { state: set }),
        }
    }
}

impl<'p, 'id, I: InterfaceRole> RuleOff<'p, 'id, I> {
    /// Set the interface's own `address`, its `rule` and its `protection`.
    pub fn set<P: ControlCommands<'id>>(
        self,
        port: &mut P,
        address: IndividualAddress,
        rule: &I::Receive<P::Caps>,
        protection: InterfaceProtection,
    ) -> RuleSet<'p, 'id, I> {
        let place = self.place;
        // RIGHTS: an off view is made of a place off only, whose one right this is; it is lent
        // to the port's write and its successor written over the place's.
        port.set_receive(
            Sealed::new(),
            &receive_off::<I>(),
            address,
            rule,
            protection,
        );
        place.state = RuleState::Set(receiving(), protection);
        RuleSet { place }
    }
}

impl<'p, 'id, I: InterfaceRole> RuleSet<'p, 'id, I> {
    /// Change the rule and the protection: the place stays set.
    pub fn change<P: ControlCommands<'id>>(
        &mut self,
        port: &mut P,
        rule: &I::Receive<P::Caps>,
        protection: InterfaceProtection,
    ) {
        // RIGHTS: a set view is made of a set place only, whose one right this is.
        port.change_receive(Sealed::new(), &receiving::<I>(), rule, protection);
        self.place.state = RuleState::Set(receiving(), protection);
    }

    /// End the rule: the address, the rule and the protection leave the hardware.
    pub fn end<P: ControlCommands<'id>>(self, port: &mut P) -> RuleOff<'p, 'id, I> {
        let place = self.place;
        // RIGHTS: a set view is made of a set place only, whose one right this is; it is lent to
        // the port's write and its successor written over the place's.
        port.end_receive(Sealed::new(), &receiving::<I>());
        place.state = RuleState::Off(receive_off());
        RuleOff { place }
    }
}

/// What the access point's TSF is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TsfIs {
    /// It does not count.
    Stopped,
    /// It counts from this instant.
    Running(Instant),
}

enum TsfState<'id> {
    Stopped(TsfStopped<'id>),
    Running(TsfRunning<'id>, Instant),
}

/// The place of the access point's TSF: stopped, or running since an instant.
pub struct TsfPlace<'id> {
    state: TsfState<'id>,
}

/// The proof of the TSF's place's state, borrowing the place.
pub enum TsfNow<'p, 'id> {
    /// Stopped.
    Stopped(TsfStands<'p, 'id>),
    /// Running.
    Running(TsfRuns<'p, 'id>),
}

/// The TSF's place, stopped.
pub struct TsfStands<'p, 'id> {
    place: &'p mut TsfPlace<'id>,
}

/// The TSF's place, running.
pub struct TsfRuns<'p, 'id> {
    place: &'p mut TsfPlace<'id>,
    zero: Instant,
}

impl<'id> TsfPlace<'id> {
    /// The TSF's place, stopped.
    pub const fn new(stopped: TsfStopped<'id>) -> Self {
        Self {
            state: TsfState::Stopped(stopped),
        }
    }

    /// What the TSF is.
    pub const fn is(&self) -> TsfIs {
        match self.state {
            TsfState::Stopped(_) => TsfIs::Stopped,
            TsfState::Running(_, zero) => TsfIs::Running(zero),
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> TsfNow<'_, 'id> {
        match self.state {
            TsfState::Stopped(_) => TsfNow::Stopped(TsfStands { place: self }),
            TsfState::Running(_, zero) => TsfNow::Running(TsfRuns { place: self, zero }),
        }
    }

    /// The radio stopped, and stopped the TSF. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>) {
        // RIGHTS: the TSF's right is re-made stopped.
        self.state = TsfState::Stopped(tsf_stopped());
    }

    /// The right, stopped, for the data's stop that gives its rights back.
    ///
    /// # Errors
    ///
    /// The place, as it is: the TSF runs.
    pub fn into_stopped(self) -> Result<TsfStopped<'id>, Self> {
        match self.state {
            TsfState::Stopped(stopped) => Ok(stopped),
            running @ TsfState::Running(..) => Err(Self { state: running }),
        }
    }
}

impl<'id> From<TsfStopped<'id>> for TsfPlace<'id> {
    fn from(stopped: TsfStopped<'id>) -> Self {
        Self::new(stopped)
    }
}

impl<'p, 'id> TsfStands<'p, 'id> {
    /// Start it from zero.
    pub fn start<P: ControlCommands<'id>>(self, port: &mut P) -> TsfRuns<'p, 'id> {
        let place = self.place;
        // RIGHTS: a view of a stopped place is made of one alone, whose one right this is; it is
        // lent to the port's write and its successor written over the place's.
        let zero = port.start_tsf(Sealed::new(), &tsf_stopped());
        place.state = TsfState::Running(tsf_running(), zero);
        TsfRuns { place, zero }
    }
}

impl<'p, 'id> TsfRuns<'p, 'id> {
    /// The instant from which it counts.
    pub const fn zero(&self) -> Instant {
        self.zero
    }

    /// Stop it.
    pub fn stop<P: ControlCommands<'id>>(self, port: &mut P) -> TsfStands<'p, 'id> {
        let place = self.place;
        // RIGHTS: a view of a running place is made of one alone, whose one right this is; it is
        // lent to the port's write and its successor written over the place's.
        port.stop_tsf(Sealed::new(), &tsf_running());
        place.state = TsfState::Stopped(tsf_stopped());
        TsfStands { place }
    }
}

/// What a receive agreement's place is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgreementIs {
    /// Its slot, empty.
    Slot,
    /// An agreement runs.
    Running,
}

enum AgreementState<'id, I, S, A> {
    Slot(AgreementSlot<'id, I>, S),
    Running(Agreement<'id, I>, A),
}

/// A receive Block Ack agreement's place of the interface `I`: its slot
/// empty, with `S`, what its holder keeps of an empty slot, or an
/// agreement running, with `A`, what its holder keeps of it.
pub struct AgreementPlace<'id, I, S = (), A = ()> {
    state: AgreementState<'id, I, S, A>,
}

/// What a running agreement's place holds next.
pub enum AgreementNext<S, K> {
    /// The same agreement: nothing is written.
    Stays,
    /// None: the agreement ends, and the holder keeps this of the empty slot.
    Ends(S),
    /// This one, which begins in the place of the one that ends, at once; what the holder keeps
    /// stays.
    BeginsAnew(SupportedBlockAck<K>),
}

/// What a write of an agreement's place did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgreementWritten {
    /// An agreement is added.
    Added,
    /// The agreement ended: the slot is empty.
    Ended,
    /// The agreement ended and another began in its place.
    BegunAnew,
}

/// What the holder keeps of an agreement's place, read as its state has
/// it.
pub enum AgreementData<'p, S, A> {
    /// Its slot's.
    Slot(&'p S),
    /// Its running agreement's.
    Running(&'p A),
}

/// The same, lent.
pub enum AgreementDataMut<'p, S, A> {
    /// Its slot's.
    Slot(&'p mut S),
    /// Its running agreement's.
    Running(&'p mut A),
}

impl<'id, I, S, A> AgreementPlace<'id, I, S, A> {
    /// The place of `slot`, empty, with `data`.
    pub const fn new(slot: AgreementSlot<'id, I>, data: S) -> Self {
        Self {
            state: AgreementState::Slot(slot, data),
        }
    }

    /// The place among its interface's.
    pub const fn at(&self) -> AgreementAt {
        match &self.state {
            AgreementState::Slot(slot, _) => slot.at,
            AgreementState::Running(agreement, _) => agreement.at,
        }
    }

    /// What the place is.
    pub const fn is(&self) -> AgreementIs {
        match self.state {
            AgreementState::Slot(..) => AgreementIs::Slot,
            AgreementState::Running(..) => AgreementIs::Running,
        }
    }

    /// What its holder keeps of it.
    #[optimize(speed)] pub const fn data(&self) -> AgreementData<'_, S, A> {
        match &self.state {
            AgreementState::Slot(_, data) => AgreementData::Slot(data),
            AgreementState::Running(_, data) => AgreementData::Running(data),
        }
    }

    /// The same, lent.
    #[optimize(speed)] pub const fn data_mut(&mut self) -> AgreementDataMut<'_, S, A> {
        match &mut self.state {
            AgreementState::Slot(_, data) => AgreementDataMut::Slot(data),
            AgreementState::Running(_, data) => AgreementDataMut::Running(data),
        }
    }

    /// The radio stopped: its reset cleared the hardware's entry, so the
    /// slot is empty; a running agreement's data become its slot's by
    /// `ended`. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>, ended: impl FnOnce(&mut A) -> S) {
        let at = self.at();
        // RIGHTS: a running agreement's right is re-made an empty slot from
        // its index; an empty slot stays.
        if let AgreementState::Running(_, data) = &mut self.state {
            let slot = ended(data);
            self.state = AgreementState::Slot(agreement_slot(at), slot);
        }
    }
}

impl<'id, I: InterfaceRole, S, A> AgreementPlace<'id, I, S, A> {
    /// The empty slot and its data, for the data's stop that gives its
    /// rights back: a running agreement is ended first, its data becoming
    /// its slot's by `ended`. It cannot refuse.
    pub fn into_slot<P: LinkCommands<'id>>(
        self,
        port: &mut P,
        ended: impl FnOnce(&mut A) -> S,
    ) -> (AgreementSlot<'id, I>, S) {
        match self.state {
            AgreementState::Slot(slot, data) => (slot, data),
            AgreementState::Running(agreement, mut data) => {
                // RIGHTS: the running agreement is lent to its end and the
                // empty slot, its successor, made from its index.
                port.end_agreement(Sealed::new(), &agreement);
                (agreement_slot(agreement.at), ended(&mut data))
            }
        }
    }

    /// Write what the place's state asks for, as [`KeyPlace::write`]: in an empty slot the
    /// agreement that `add` gives of what is kept there, with what the holder keeps of it while
    /// it runs; of a running one what `next` says of what is kept of it.
    pub fn write<P: LinkCommands<'id>>(
        &mut self,
        port: &mut P,
        add: impl FnOnce(&mut S) -> Option<(SupportedBlockAck<P::Caps>, A)>,
        next: impl FnOnce(&mut A) -> AgreementNext<S, P::Caps>,
    ) -> Option<AgreementWritten> {
        match &mut self.state {
            AgreementState::Slot(slot, kept) => {
                let (agreement, data) = add(kept)?;
                // RIGHTS: the slot is lent to the port's write and the running agreement, its
                // successor, written over it.
                let at = slot.at;
                port.add_agreement(Sealed::new(), slot, &agreement);
                let (_, tid, _, _) = agreement.get();
                self.state = AgreementState::Running(self::agreement(at, tid), data);
                Some(AgreementWritten::Added)
            }
            AgreementState::Running(running, data) => match next(data) {
                AgreementNext::Stays => None,
                AgreementNext::Ends(kept) => {
                    // RIGHTS: the agreement is lent to its end and the empty slot, its successor,
                    // written over it.
                    let at = running.at;
                    port.end_agreement(Sealed::new(), running);
                    self.state = AgreementState::Slot(agreement_slot(at), kept);
                    Some(AgreementWritten::Ended)
                }
                AgreementNext::BeginsAnew(agreement) => {
                    // RIGHTS: the running agreement is lent to the port's end, the empty slot, its
                    // successor, to the write that follows, and the new one written over both.
                    let at = running.at;
                    port.end_agreement(Sealed::new(), running);
                    port.add_agreement(Sealed::new(), &agreement_slot::<I>(at), &agreement);
                    let (_, tid, _, _) = agreement.get();
                    *running = self::agreement(at, tid);
                    Some(AgreementWritten::BegunAnew)
                }
            },
        }
    }
}

/// What the transmit gate is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateIs {
    /// Shut: nothing goes, and nothing is on the air.
    Shut,
    /// Open: chains go.
    Open,
    /// Its closing runs: nothing new goes.
    Closing,
}

/// The place of an installation's transmit gate: shut, open, or closing.
/// The mint makes the one place ([`Install`](crate::Install)), and what the
/// gate is lies here alone: who acts on it is lent a view
/// ([`TransmitGate::now`]). Its closing is the data plane's one operation
/// that is begun and polled.
pub struct TransmitGate<'id> {
    is: GateIs,
    brand: PhantomData<fn(&'id ()) -> &'id ()>,
}

/// The gate's place now: a view of its state, borrowing the place.
pub enum GateNow<'p, 'id> {
    /// Shut.
    Shut(ShutGate<'p, 'id>),
    /// Open.
    Open(OpenGate<'p, 'id>),
    /// Closing.
    Closing(ClosingGate<'p, 'id>),
}

/// The gate's place, shut: what a retune's request is made under.
pub struct ShutGate<'p, 'id> {
    place: &'p mut TransmitGate<'id>,
}

/// The gate's place, open: what a chain's publication is lent.
pub struct OpenGate<'p, 'id> {
    place: &'p mut TransmitGate<'id>,
}

/// The gate's place, closing.
pub struct ClosingGate<'p, 'id> {
    place: &'p mut TransmitGate<'id>,
}

impl<'id> TransmitGate<'id> {
    /// The gate's place, shut, as the mint makes it.
    pub(crate) const fn shut() -> Self {
        Self {
            is: GateIs::Shut,
            brand: PhantomData,
        }
    }

    /// A shut gate made without an installation's mint: for the tests of a
    /// core that asks under it, never a product build.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn forge() -> Self {
        Self::shut()
    }

    /// What the gate is.
    #[optimize(speed)] pub const fn is(&self) -> GateIs {
        self.is
    }

    /// The view of the place's state.
    #[optimize(speed)] pub const fn now(&mut self) -> GateNow<'_, 'id> {
        match self.is {
            GateIs::Shut => GateNow::Shut(ShutGate { place: self }),
            GateIs::Open => GateNow::Open(OpenGate { place: self }),
            GateIs::Closing => GateNow::Closing(ClosingGate { place: self }),
        }
    }

    /// The radio stopped: the gate is shut. It cannot refuse.
    pub const fn rest(&mut self, _stopped: &Stopped<'id>) {
        self.is = GateIs::Shut;
    }

    /// The end of the installation's data, behind its retirement: whoever holds the gate, the
    /// installation's one, gave back every room that it was given. It cannot refuse.
    pub const fn rooms_home(&mut self, retired: Retired<'id>) -> RoomsHome<'id> {
        self.is = GateIs::Shut;
        retired.rooms_home()
    }
}

impl<'p, 'id> ShutGate<'p, 'id> {
    /// Open the gate of the radio, which `_running` proves to run: from now chains go.
    pub fn open<P: GatePort<'id>>(
        self,
        port: &mut P,
        _running: &Running<'id>,
    ) -> OpenGate<'p, 'id> {
        let place = self.place;
        port.gate_opened(Sealed::new());
        place.is = GateIs::Open;
        OpenGate { place }
    }
}

impl<'p, 'id> OpenGate<'p, 'id> {
    /// Begin the gate's closing: nothing new goes from now.
    pub fn begin_close<P: GatePort<'id>>(self, port: &mut P, now: Instant) -> ClosingGate<'p, 'id> {
        let place = self.place;
        port.begin_close(Sealed::new(), now);
        place.is = GateIs::Closing;
        ClosingGate { place }
    }
}

impl<'p, 'id> ClosingGate<'p, 'id> {
    /// Poll the gate's closing: once what is on the air
    /// ended, the place is shut.
    ///
    /// # Errors
    ///
    /// The place, still closing.
    pub fn poll<P: GatePort<'id>>(
        self,
        port: &mut P,
        now: Instant,
    ) -> Result<ShutGate<'p, 'id>, Self> {
        let place = self.place;
        if port.poll_close(Sealed::new(), now).is_pending() {
            return Err(Self { place });
        }
        place.is = GateIs::Shut;
        Ok(ShutGate { place })
    }
}

macro_rules! place_debug {
    ($($place:ident<$($generic:ident),*> => $what:literal),* $(,)?) => {$(
        impl<$($generic),*> core::fmt::Debug for $place<'_, $($generic),*> {
            fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                formatter
                    .debug_struct($what)
                    .field("at", &self.at())
                    .field("is", &self.is())
                    .finish()
            }
        }
    )*};
}
place_debug!(
    KeyPlace<I, L> => "KeyPlace",
    GroupPlace<I> => "GroupPlace",
    AgreementPlace<I, S, A> => "AgreementPlace",
);

impl<I> core::fmt::Debug for RulePlace<'_, I> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("RulePlace")
            .field(&self.is())
            .finish()
    }
}

impl core::fmt::Debug for TsfPlace<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_tuple("TsfPlace").field(&self.is()).finish()
    }
}

impl core::fmt::Debug for TransmitGate<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("TransmitGate")
            .field(&self.is())
            .finish()
    }
}

const fn pairwise_slot<'id, I>(at: PairwiseAt) -> PairwiseSlot<'id, I> {
    PairwiseSlot {
        at,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn installed_pairwise<'id, I>(at: PairwiseAt) -> InstalledPairwise<'id, I> {
    InstalledPairwise {
        at,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn group_slot<'id, I>(at: GroupAt) -> GroupSlot<'id, I> {
    GroupSlot {
        at,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn installed_group<'id, I>(at: GroupAt) -> InstalledGroup<'id, I> {
    InstalledGroup {
        at,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn receive_off<'id, I>() -> ReceiveOff<'id, I> {
    ReceiveOff {
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn tsf_stopped<'id>() -> TsfStopped<'id> {
    TsfStopped { brand: PhantomData }
}

const fn tsf_running<'id>() -> TsfRunning<'id> {
    TsfRunning { brand: PhantomData }
}

const fn receiving<'id, I>() -> Receiving<'id, I> {
    Receiving {
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn agreement_slot<'id, I>(at: AgreementAt) -> AgreementSlot<'id, I> {
    AgreementSlot {
        at,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn agreement<'id, I>(at: AgreementAt, tid: Tid) -> Agreement<'id, I> {
    Agreement {
        at,
        tid,
        brand: PhantomData,
        interface: PhantomData,
    }
}
