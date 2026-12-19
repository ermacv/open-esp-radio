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
//! A place's state is read as a proof that borrows it (`now`), and the
//! transitions are the proof's. Every statement here that moves a right
//! is marked `RIGHTS:`.

use core::marker::PhantomData;

use oer_portable_time::Instant;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::security::Spp;

use super::{
    Agreement, AgreementSlot, ControlCommands, GroupSlot, InstalledGroup, InstalledPairwise,
    LinkCommands, PairwiseSlot, PortSink, ReceiveOff, Receiving, Sealed, TransmitPort,
};
use crate::life::Stopped;
use crate::{GateClosed, GateOpen, InterfaceRole, SupportedBlockAck};

/// What a pairwise key's place is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyIs {
    /// Empty.
    Empty,
    /// A key is installed.
    Installed,
}

enum KeyState<'id, I, L> {
    Empty(PairwiseSlot<'id, I>),
    Installed(InstalledPairwise<'id, I>, L),
}

/// A pairwise key's place of the interface `I`: empty, or its key
/// installed, with `L`, what the holder keeps of the installed key.
pub struct KeyPlace<'id, I, L = ()> {
    state: KeyState<'id, I, L>,
}

/// The proof of a pairwise key's place's state, borrowing the place.
pub enum KeyNow<'p, 'id, I, L> {
    /// Empty.
    Empty(EmptyKey<'p, 'id, I, L>),
    /// A key is installed.
    Installed(LiveKey<'p, 'id, I, L>),
}

/// An empty pairwise key's place.
pub struct EmptyKey<'p, 'id, I, L> {
    place: &'p mut KeyPlace<'id, I, L>,
}

/// A pairwise key's place with its key installed.
pub struct LiveKey<'p, 'id, I, L> {
    place: &'p mut KeyPlace<'id, I, L>,
}

impl<'id, I, L> KeyPlace<'id, I, L> {
    /// The place of `slot`, empty.
    pub const fn new(slot: PairwiseSlot<'id, I>) -> Self {
        Self {
            state: KeyState::Empty(slot),
        }
    }

    /// The place's index among its interface's.
    pub const fn index(&self) -> u8 {
        match &self.state {
            KeyState::Empty(slot) => slot.index,
            KeyState::Installed(installed, _) => installed.index,
        }
    }

    /// What the place is.
    pub const fn is(&self) -> KeyIs {
        match self.state {
            KeyState::Empty(_) => KeyIs::Empty,
            KeyState::Installed(..) => KeyIs::Installed,
        }
    }

    /// What the holder keeps of the installed key; none when the place is
    /// empty.
    pub const fn live(&self) -> Option<&L> {
        match &self.state {
            KeyState::Installed(_, live) => Some(live),
            KeyState::Empty(_) => None,
        }
    }

    /// The same, lent.
    pub const fn live_mut(&mut self) -> Option<&mut L> {
        match &mut self.state {
            KeyState::Installed(_, live) => Some(live),
            KeyState::Empty(_) => None,
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> KeyNow<'_, 'id, I, L> {
        match self.state {
            KeyState::Empty(_) => KeyNow::Empty(EmptyKey { place: self }),
            KeyState::Installed(..) => KeyNow::Installed(LiveKey { place: self }),
        }
    }

    /// The radio stopped: its reset cleared the hardware's entry, so the
    /// place is empty; what the holder kept of a key installed goes to
    /// `ended`. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>, ended: impl FnOnce(&mut L)) {
        let at = self.index();
        if let KeyState::Installed(_, live) = &mut self.state {
            ended(live);
        }
        // RIGHTS: the place's right is re-made empty from its index.
        self.state = KeyState::Empty(pairwise_slot(at));
    }

    /// The empty slot, for the data's stop that gives its rights back.
    ///
    /// # Errors
    ///
    /// The place, as it is: a key is installed.
    pub fn into_slot(self) -> Result<PairwiseSlot<'id, I>, Self> {
        match self.state {
            KeyState::Empty(slot) => Ok(slot),
            installed @ KeyState::Installed(..) => Err(Self { state: installed }),
        }
    }
}

impl<'p, 'id, I: InterfaceRole, L> EmptyKey<'p, 'id, I, L> {
    /// Install `key` for `peer` with the association's SPP A-MSDU decision
    /// `spp`; `live` is what the holder keeps of it while it is installed.
    pub fn install<P: LinkCommands<'id>>(
        self,
        port: &mut P,
        peer: IndividualAddress,
        key: &Ccmp128Key,
        spp: Spp,
        live: L,
    ) -> LiveKey<'p, 'id, I, L> {
        let place = self.place;
        // RIGHTS: an empty view is made of an empty place only; its slot is
        // lent to the port's write and the installed key, its successor,
        // written over it.
        if let KeyState::Empty(slot) = &place.state {
            let at = slot.index;
            port.install_pairwise(Sealed::new(), slot, peer, key, spp);
            place.state = KeyState::Installed(installed_pairwise(at), live);
        }
        LiveKey { place }
    }
}

impl<'p, 'id, I: InterfaceRole, L> LiveKey<'p, 'id, I, L> {
    /// What the holder keeps of the installed key.
    pub const fn live(&mut self) -> Option<&mut L> {
        self.place.live_mut()
    }

    /// Remove the installed key; what the holder kept of it goes to
    /// `ended`.
    pub fn remove<P: LinkCommands<'id>>(
        self,
        port: &mut P,
        ended: impl FnOnce(&mut L),
    ) -> EmptyKey<'p, 'id, I, L> {
        let place = self.place;
        // RIGHTS: an installed view is made of a place whose key is
        // installed; the key is lent to the port's write and the empty
        // slot, its successor, written over it.
        if let KeyState::Installed(installed, live) = &mut place.state {
            let at = installed.index;
            port.remove_pairwise(Sealed::new(), installed);
            ended(live);
            place.state = KeyState::Empty(pairwise_slot(at));
        }
        EmptyKey { place }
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

enum GroupState<'id, I> {
    Empty(GroupSlot<'id, I>),
    Installed(InstalledGroup<'id, I>),
}

/// A group key's place of the interface `I`: empty, or its key installed.
pub struct GroupPlace<'id, I> {
    state: GroupState<'id, I>,
}

/// The proof of a group key's place's state, borrowing the place.
pub enum GroupNow<'p, 'id, I> {
    /// Empty.
    Empty(EmptyGroup<'p, 'id, I>),
    /// A key is installed.
    Installed(LiveGroup<'p, 'id, I>),
}

/// An empty group key's place.
pub struct EmptyGroup<'p, 'id, I> {
    place: &'p mut GroupPlace<'id, I>,
}

/// A group key's place with its key installed.
pub struct LiveGroup<'p, 'id, I> {
    place: &'p mut GroupPlace<'id, I>,
}

impl<'id, I> GroupPlace<'id, I> {
    /// The place of `slot`, empty.
    pub const fn new(slot: GroupSlot<'id, I>) -> Self {
        Self {
            state: GroupState::Empty(slot),
        }
    }

    /// The place's index among its interface's.
    pub const fn index(&self) -> u8 {
        match &self.state {
            GroupState::Empty(slot) => slot.index,
            GroupState::Installed(installed) => installed.index,
        }
    }

    /// What the place is.
    pub const fn is(&self) -> GroupIs {
        match self.state {
            GroupState::Empty(_) => GroupIs::Empty,
            GroupState::Installed(_) => GroupIs::Installed,
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> GroupNow<'_, 'id, I> {
        match self.state {
            GroupState::Empty(_) => GroupNow::Empty(EmptyGroup { place: self }),
            GroupState::Installed(_) => GroupNow::Installed(LiveGroup { place: self }),
        }
    }

    /// The radio stopped: its reset cleared the hardware's entry, so the
    /// place is empty. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>) {
        // RIGHTS: the place's right is re-made empty from its index.
        self.state = GroupState::Empty(group_slot(self.index()));
    }

    /// The empty slot, for the data's stop that gives its rights back.
    ///
    /// # Errors
    ///
    /// The place, as it is: a key is installed.
    pub fn into_slot(self) -> Result<GroupSlot<'id, I>, Self> {
        match self.state {
            GroupState::Empty(slot) => Ok(slot),
            installed @ GroupState::Installed(_) => Err(Self { state: installed }),
        }
    }
}

impl<'p, 'id, I: InterfaceRole> EmptyGroup<'p, 'id, I> {
    /// Install `key` under `key_id`.
    pub fn install<P: ControlCommands<'id>>(
        self,
        port: &mut P,
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    ) -> LiveGroup<'p, 'id, I> {
        let place = self.place;
        // RIGHTS: an empty view is made of an empty place only; its slot is
        // lent to the port's write and the installed key written over it.
        if let GroupState::Empty(slot) = &place.state {
            let at = slot.index;
            port.install_group(Sealed::new(), slot, key_id, key);
            place.state = GroupState::Installed(installed_group(at));
        }
        LiveGroup { place }
    }
}

impl<'p, 'id, I: InterfaceRole> LiveGroup<'p, 'id, I> {
    /// Replace the installed key by `key` under `key_id`: the place stays
    /// installed.
    pub fn replace<P: ControlCommands<'id>>(
        &mut self,
        port: &mut P,
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    ) {
        if let GroupState::Installed(installed) = &self.place.state {
            port.replace_group(Sealed::new(), installed, key_id, key);
        }
    }

    /// Make the installed key the one received under its ID: the place
    /// stays installed.
    pub fn select<P: ControlCommands<'id>>(&mut self, port: &mut P) {
        if let GroupState::Installed(installed) = &self.place.state {
            port.select_group(Sealed::new(), installed);
        }
    }

    /// Remove the installed key.
    pub fn remove<P: ControlCommands<'id>>(self, port: &mut P) -> EmptyGroup<'p, 'id, I> {
        let place = self.place;
        // RIGHTS: an installed view is made of an installed place only; the
        // key is lent to the port's write and the empty slot written over
        // it.
        if let GroupState::Installed(installed) = &place.state {
            let at = installed.index;
            port.remove_group(Sealed::new(), installed);
            place.state = GroupState::Empty(group_slot(at));
        }
        EmptyGroup { place }
    }
}

/// What an interface's receive rule is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuleIs {
    /// Off: the hardware holds neither the interface's address nor a rule.
    Off,
    /// Set.
    Set,
}

enum RuleState<'id, I> {
    Off(ReceiveOff<'id, I>),
    Set(Receiving<'id, I>),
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
    pub const fn is(&self) -> RuleIs {
        match self.state {
            RuleState::Off(_) => RuleIs::Off,
            RuleState::Set(_) => RuleIs::Set,
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> RuleNow<'_, 'id, I> {
        match self.state {
            RuleState::Off(_) => RuleNow::Off(RuleOff { place: self }),
            RuleState::Set(_) => RuleNow::Set(RuleSet { place: self }),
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
            set @ RuleState::Set(_) => Err(Self { state: set }),
        }
    }
}

impl<'p, 'id, I: InterfaceRole> RuleOff<'p, 'id, I> {
    /// Set the interface's own `address` and its `rule`.
    pub fn set<P: ControlCommands<'id>>(
        self,
        port: &mut P,
        address: IndividualAddress,
        rule: &I::Receive<P::Caps>,
    ) -> RuleSet<'p, 'id, I> {
        let place = self.place;
        // RIGHTS: an off view is made of a place off only; the rule's right
        // is lent to the port's write and its successor written over it.
        if let RuleState::Off(off) = &place.state {
            port.set_receive(Sealed::new(), off, address, rule);
            place.state = RuleState::Set(receiving());
        }
        RuleSet { place }
    }
}

impl<'p, 'id, I: InterfaceRole> RuleSet<'p, 'id, I> {
    /// Change the rule: the place stays set.
    pub fn change<P: ControlCommands<'id>>(&mut self, port: &mut P, rule: &I::Receive<P::Caps>) {
        if let RuleState::Set(receiving) = &self.place.state {
            port.change_receive(Sealed::new(), receiving, rule);
        }
    }

    /// End the rule: the address and the rule leave the hardware.
    pub fn end<P: ControlCommands<'id>>(self, port: &mut P) -> RuleOff<'p, 'id, I> {
        let place = self.place;
        // RIGHTS: a set view is made of a set place only; the rule's right
        // is lent to the port's write and its successor written over it.
        if let RuleState::Set(receiving) = &place.state {
            port.end_receive(Sealed::new(), receiving);
            place.state = RuleState::Off(receive_off());
        }
        RuleOff { place }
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

/// The proof of an agreement's place's state, borrowing the place.
pub enum AgreementNow<'p, 'id, I, S, A> {
    /// Its slot, empty.
    Slot(FreeAgreement<'p, 'id, I, S, A>),
    /// An agreement runs.
    Running(LiveAgreement<'p, 'id, I, S, A>),
}

/// An agreement's place whose slot is empty.
pub struct FreeAgreement<'p, 'id, I, S, A> {
    place: &'p mut AgreementPlace<'id, I, S, A>,
}

/// An agreement's place whose agreement runs.
pub struct LiveAgreement<'p, 'id, I, S, A> {
    place: &'p mut AgreementPlace<'id, I, S, A>,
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

    /// The place's index among its interface's.
    pub const fn index(&self) -> u8 {
        match &self.state {
            AgreementState::Slot(slot, _) => slot.index,
            AgreementState::Running(agreement, _) => agreement.index,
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
    pub const fn data(&self) -> AgreementData<'_, S, A> {
        match &self.state {
            AgreementState::Slot(_, data) => AgreementData::Slot(data),
            AgreementState::Running(_, data) => AgreementData::Running(data),
        }
    }

    /// The same, lent.
    pub const fn data_mut(&mut self) -> AgreementDataMut<'_, S, A> {
        match &mut self.state {
            AgreementState::Slot(_, data) => AgreementDataMut::Slot(data),
            AgreementState::Running(_, data) => AgreementDataMut::Running(data),
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> AgreementNow<'_, 'id, I, S, A> {
        match self.state {
            AgreementState::Slot(..) => AgreementNow::Slot(FreeAgreement { place: self }),
            AgreementState::Running(..) => AgreementNow::Running(LiveAgreement { place: self }),
        }
    }

    /// The radio stopped: its reset cleared the hardware's entry, so the
    /// slot is empty; a running agreement's data become its slot's by
    /// `ended`. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>, ended: impl FnOnce(&mut A) -> S) {
        let at = self.index();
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
                let at = agreement.index;
                (agreement_slot(at), ended(&mut data))
            }
        }
    }
}

impl<'p, 'id, I: InterfaceRole, S, A> FreeAgreement<'p, 'id, I, S, A> {
    /// Add `agreement` in the slot; what the holder keeps of it while it
    /// runs is `added`'s, made from what it kept of the slot.
    pub fn add<P: LinkCommands<'id>>(
        self,
        port: &mut P,
        agreement: &SupportedBlockAck<P::Caps>,
        added: impl FnOnce(&mut S) -> A,
    ) -> LiveAgreement<'p, 'id, I, S, A> {
        let place = self.place;
        // RIGHTS: a free view is made of a place with its slot only; the
        // slot is lent to the port's write and the running agreement, its
        // successor, written over it.
        if let AgreementState::Slot(slot, data) = &mut place.state {
            let at = slot.index;
            port.add_agreement(Sealed::new(), &*slot, agreement);
            let data = added(data);
            place.state = AgreementState::Running(self::agreement(at), data);
        }
        LiveAgreement { place }
    }
}

impl<'p, 'id, I: InterfaceRole, S, A> LiveAgreement<'p, 'id, I, S, A> {
    /// End the running agreement; what the holder keeps of the empty slot
    /// is `ended`'s, made from what it kept of the agreement.
    pub fn end<P: LinkCommands<'id>>(
        self,
        port: &mut P,
        ended: impl FnOnce(&mut A) -> S,
    ) -> FreeAgreement<'p, 'id, I, S, A> {
        let place = self.place;
        // RIGHTS: a running view is made of a place whose agreement runs;
        // it is lent to the port's write and the empty slot, its
        // successor, written over it.
        if let AgreementState::Running(agreement, data) = &mut place.state {
            let at = agreement.index;
            port.end_agreement(Sealed::new(), &*agreement);
            let data = ended(data);
            place.state = AgreementState::Slot(agreement_slot(at), data);
        }
        FreeAgreement { place }
    }
}

/// What the transmit gate is, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateIs {
    /// Shut: the radio's controller holds the closed gate.
    Shut,
    /// Open: chains go.
    Open,
    /// Its closing runs: nothing new goes.
    Closing,
}

enum GateState<'id> {
    Shut,
    Open(GateOpen<'id>),
    Closing(GateOpen<'id>),
}

/// The place of the transmit gate while the data holds it: shut (the
/// radio's controller holds the closed gate), open, or closing. Its
/// closing is the data plane's one operation that is begun and polled.
pub struct TransmitGate<'id> {
    state: GateState<'id>,
}

/// The proof of the gate's place's state, borrowing the place.
pub enum GateNow<'p, 'id> {
    /// Shut.
    Shut(ShutGate<'p, 'id>),
    /// Open.
    Open(OpenGate<'p, 'id>),
    /// Closing.
    Closing(ClosingGate<'p, 'id>),
}

/// The gate's place, shut.
pub struct ShutGate<'p, 'id> {
    place: &'p mut TransmitGate<'id>,
}

/// The gate's place, open.
pub struct OpenGate<'p, 'id> {
    place: &'p mut TransmitGate<'id>,
}

/// The gate's place, closing.
pub struct ClosingGate<'p, 'id> {
    place: &'p mut TransmitGate<'id>,
}

impl<'id> TransmitGate<'id> {
    /// The gate's place, shut.
    pub const fn shut() -> Self {
        Self {
            state: GateState::Shut,
        }
    }

    /// What the gate is.
    pub const fn is(&self) -> GateIs {
        match self.state {
            GateState::Shut => GateIs::Shut,
            GateState::Open(_) => GateIs::Open,
            GateState::Closing(_) => GateIs::Closing,
        }
    }

    /// The open gate, which a chain's publication is lent: none while it is
    /// shut or closing.
    pub const fn open_gate(&self) -> Option<&GateOpen<'id>> {
        match &self.state {
            GateState::Open(open) => Some(open),
            GateState::Shut | GateState::Closing(_) => None,
        }
    }

    /// The proof of the place's state.
    pub const fn now(&mut self) -> GateNow<'_, 'id> {
        match self.state {
            GateState::Shut => GateNow::Shut(ShutGate { place: self }),
            GateState::Open(_) => GateNow::Open(OpenGate { place: self }),
            GateState::Closing(_) => GateNow::Closing(ClosingGate { place: self }),
        }
    }

    /// The radio stopped: the gate is shut, and an open or closing gate
    /// comes back closed, for its controller. It cannot refuse.
    pub fn rest(&mut self, _stopped: &Stopped<'id>) -> Option<GateClosed<'id>> {
        // RIGHTS: the gate leaves the place closed, to its controller.
        match core::mem::replace(&mut self.state, GateState::Shut) {
            GateState::Shut => None,
            GateState::Open(open) | GateState::Closing(open) => Some(crate::types::close(open)),
        }
    }
}

impl<'p, 'id> ShutGate<'p, 'id> {
    /// Open the closed gate the radio's controller lends: from now chains
    /// go.
    pub fn open<P: TransmitPort<'id>>(
        self,
        port: &mut P,
        gate: GateClosed<'id>,
    ) -> OpenGate<'p, 'id> {
        let place = self.place;
        // RIGHTS: the closed gate becomes the open one in the place.
        let open = crate::types::open(gate);
        port.gate_opened(Sealed::new(), &open);
        place.state = GateState::Open(open);
        OpenGate { place }
    }
}

impl<'p, 'id> OpenGate<'p, 'id> {
    /// Begin the gate's closing: nothing new goes from now.
    pub fn begin_close<P: TransmitPort<'id>>(
        self,
        port: &mut P,
        now: Instant,
    ) -> ClosingGate<'p, 'id> {
        let place = self.place;
        // RIGHTS: an open view is made of an open place only; the open gate
        // moves from Open to Closing in the place.
        if let GateState::Open(_) = place.state
            && let GateState::Open(open) = core::mem::replace(&mut place.state, GateState::Shut)
        {
            port.begin_close(Sealed::new(), &open, now);
            place.state = GateState::Closing(open);
        }
        ClosingGate { place }
    }
}

impl<'p, 'id> ClosingGate<'p, 'id> {
    /// Poll the gate's closing through `sink`: once what is on the air
    /// ended, the place is shut and the closed gate goes to the radio's
    /// controller.
    ///
    /// # Errors
    ///
    /// The place, still closing.
    pub fn poll<P: TransmitPort<'id>>(
        self,
        port: &mut P,
        now: Instant,
        sink: &mut impl PortSink,
    ) -> Result<(ShutGate<'p, 'id>, GateClosed<'id>), Self> {
        let place = self.place;
        let GateState::Closing(open) = &place.state else {
            return Err(Self { place });
        };
        if port.poll_close(Sealed::new(), open, now, sink).is_pending() {
            return Err(Self { place });
        }
        // RIGHTS: the gate leaves the place closed, to its controller.
        match core::mem::replace(&mut place.state, GateState::Shut) {
            GateState::Closing(open) | GateState::Open(open) => {
                Ok((ShutGate { place }, crate::types::close(open)))
            }
            GateState::Shut => Err(Self { place }),
        }
    }
}

macro_rules! place_debug {
    ($($place:ident<$($generic:ident),*> => $what:literal),* $(,)?) => {$(
        impl<$($generic),*> core::fmt::Debug for $place<'_, $($generic),*> {
            fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                formatter
                    .debug_struct($what)
                    .field("index", &self.index())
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

impl core::fmt::Debug for TransmitGate<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("TransmitGate")
            .field(&self.is())
            .finish()
    }
}

const fn pairwise_slot<'id, I>(index: u8) -> PairwiseSlot<'id, I> {
    PairwiseSlot {
        index,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn installed_pairwise<'id, I>(index: u8) -> InstalledPairwise<'id, I> {
    InstalledPairwise {
        index,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn group_slot<'id, I>(index: u8) -> GroupSlot<'id, I> {
    GroupSlot {
        index,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn installed_group<'id, I>(index: u8) -> InstalledGroup<'id, I> {
    InstalledGroup {
        index,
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

const fn receiving<'id, I>() -> Receiving<'id, I> {
    Receiving {
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn agreement_slot<'id, I>(index: u8) -> AgreementSlot<'id, I> {
    AgreementSlot {
        index,
        brand: PhantomData,
        interface: PhantomData,
    }
}

const fn agreement<'id, I>(index: u8) -> Agreement<'id, I> {
    Agreement {
        index,
        brand: PhantomData,
        interface: PhantomData,
    }
}
