//! Receive as a round (`design/port-contract-2026-11-16.md`, section 4):
//! everything the engine does with received units it does inside one
//! borrowed value, which services the ring once and returns, at its close,
//! every unit not taken.
//!
//! A unit stays in the port's staging place from the ring's service to its
//! return; it is read in place and named by its handle. The round is the
//! contract's: a core reaches the port's primitives only through it (they
//! take a seal this crate alone makes), and it borrows the port for its
//! life, so the bounds of section 5 hold by its code: two port calls of a
//! round's own (its opening and its close), the ring serviced once.

use core::marker::PhantomData;
use core::num::NonZeroU8;
use oer_protocols_ieee802_wire::Eui48;

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_wire::frame::{
    DecodedHeader, FrameControl, FrameControlFields, FrameType,
};

use crate::data::Sealed;
use crate::life::PortBase;
use crate::rx::RxMetadata;

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

/// The most staging places a port has: a round's sets are words.
pub const PLACES: usize = 64;

/// A received MPDU's header, decoded and checked once, when the port
/// staged the unit: its fields, without the bytes, which stay in the place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxHeader {
    /// The Frame Control field.
    pub control: FrameControl,
    /// Address 1.
    pub receiver: Eui48,
    /// Address 2.
    pub transmitter: Eui48,
    /// Address 3.
    pub address3: Eui48,
    /// The Sequence Control field.
    pub sequence_control: oer_protocols_ieee80211_wire::sequence::SequenceControl,
    /// The QoS Control field, when the frame has one.
    pub qos: Option<oer_protocols_ieee80211_wire::frame::QosControl>,
    /// The offset of the body.
    pub body: u16,
}

impl RxHeader {
    /// The fields of `decoded`, a header of `frame`.
    pub fn of(decoded: &DecodedHeader<'_>, frame: &[u8]) -> Option<Self> {
        let body = frame.len().checked_sub(decoded.body().len())?;
        Some(Self {
            control: decoded.control(),
            receiver: decoded.receiver(),
            transmitter: decoded.transmitter(),
            address3: decoded.address3(),
            sequence_control: decoded.sequence_control(),
            qos: decoded.qos(),
            body: u16::try_from(body).ok()?,
        })
    }
}

/// What a staged unit is, classified once at its staging.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxHead {
    /// A data or a management frame, with its header decoded.
    Frame(RxHeader),
    /// A control frame, with its Frame Control field: its reader parses
    /// its body (a BlockAckReq).
    Control(FrameControlFields),
}

impl RxHead {
    /// The class of `frame`: `None` for a frame that is neither, which the
    /// port counts and gives back to the ring at its staging, as a frame
    /// the air damaged.
    pub fn of(frame: &[u8]) -> Option<Self> {
        if let Some(header) =
            DecodedHeader::decode(frame).and_then(|decoded| RxHeader::of(&decoded, frame))
        {
            return Some(Self::Frame(header));
        }
        let (&control, _) = frame.split_first_chunk::<2>()?;
        let control = FrameControlFields::from_bytes(control);
        (control.version() == 0 && control.kind() == FrameType::Control)
            .then_some(Self::Control(control))
    }

    /// The decoded header of a data or a management frame.
    pub const fn header(&self) -> Option<&RxHeader> {
        match self {
            Self::Frame(header) => Some(header),
            Self::Control(_) => None,
        }
    }
}

/// A staged unit, as the port holds it in its place.
#[derive(Debug)]
pub struct Staged<M> {
    /// What it is, classified once.
    pub head: RxHead,
    /// What the hardware observed of it.
    pub meta: M,
}

impl<M> Staged<M> {
    /// What stands in a port's table for a place that no unit was staged into
    /// yet, `meta` its evidence of nothing. No handle names it: a handle is of a
    /// place the port staged.
    pub const fn vacant(meta: M) -> Self {
        Self {
            head: RxHead::Control(FrameControlFields::from_bytes([0; 2])),
            meta,
        }
    }
}

/// A unit read in place: its header, the hardware's evidence, the bytes.
#[derive(Debug)]
pub struct Received<'a, M> {
    /// What it is, classified once.
    pub head: &'a RxHead,
    /// What the hardware observed.
    pub meta: &'a M,
    /// The MPDU, from its header to the end of its body.
    pub bytes: &'a [u8],
}

/// The Ethernet addresses written in a taken unit's place, before an
/// EtherType its LLC/SNAP header already holds: the place's bytes become an
/// Ethernet frame from `at`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EthernetAddresses {
    /// The Destination Address.
    pub destination: Eui48,
    /// The Source Address.
    pub source: Eui48,
    /// The offset of the EtherType in the unit: the addresses take the
    /// twelve octets before it.
    pub ether_type_at: u16,
}

impl EthernetAddresses {
    /// Write them into `unit`, a unit's bytes.
    fn write(self, unit: &mut [u8]) -> Result<(), OutsideTheUnit> {
        let end = usize::from(self.ether_type_at);
        let target = end
            .checked_sub(12)
            .and_then(|start| unit.get_mut(start..end))
            .and_then(|target| target.first_chunk_mut::<12>())
            .ok_or(OutsideTheUnit)?;
        let [d0, d1, d2, d3, d4, d5] = self.destination.octets();
        let [s0, s1, s2, s3, s4, s5] = self.source.octets();
        *target = [d0, d1, d2, d3, d4, d5, s0, s1, s2, s3, s4, s5];
        Ok(())
    }
}

/// The addresses fall outside the unit's bytes: nothing was written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutsideTheUnit;

/// What the port gives of a staged unit as it is taken: the owner of its buffer, or nothing.
#[derive(Debug)]
pub enum Taken<H> {
    /// The unit's buffer goes with it.
    Lendable(H),
    /// The unit lies in the port's own memory and stays there.
    Joined,
}

/// A taken unit that can be lent: its place, and the owner of its buffer.
///
/// Its head and its evidence stay in the port's table, its octets are read through the owner. One
/// that is dropped brings its buffer home by itself, and nobody learns whose place that was: the
/// place stays taken until the radio's stop, which frees it.
#[must_use = "a taken unit is released or lent: dropped, it leaves its place taken until the stop"]
#[derive(Debug)]
pub struct Lendable<'id, H> {
    place: Index<PLACES>,
    held: H,
    brand: Brand<'id>,
}

impl<H> Lendable<'_, H> {
    /// The unit's place.
    pub const fn place(&self) -> Index<PLACES> {
        self.place
    }
}

/// A taken unit that cannot be lent.
///
/// It holds a place of the port's of which there are few, beside its staging place: with all of
/// them taken the port leaves the next such unit in the ring, and what is behind it. So the engine
/// keeps it for nothing: it copies it or gives it back in the round that staged it.
#[must_use = "a taken unit is released: dropped, it leaves its place taken until the stop"]
#[derive(Debug)]
pub struct Joined<'id> {
    place: Index<PLACES>,
    brand: Brand<'id>,
}

/// A unit the engine took.
#[must_use = "a taken unit is released or lent"]
#[derive(Debug)]
pub enum UnitHandle<'id, H> {
    /// It can be lent.
    Lendable(Lendable<'id, H>),
    /// It cannot.
    Joined(Joined<'id>),
}

impl<H> UnitHandle<'_, H> {
    /// The unit's place.
    pub const fn place(&self) -> Index<PLACES> {
        match self {
            Self::Lendable(unit) => unit.place,
            Self::Joined(unit) => unit.place,
        }
    }
}

impl<'id, H> From<Lendable<'id, H>> for UnitHandle<'id, H> {
    fn from(unit: Lendable<'id, H>) -> Self {
        Self::Lendable(unit)
    }
}

impl<'id, H> From<Joined<'id>> for UnitHandle<'id, H> {
    fn from(unit: Joined<'id>) -> Self {
        Self::Joined(unit)
    }
}

/// A taken unit of either kind, to read.
#[derive(Debug)]
pub enum UnitRef<'u, 'id, H> {
    /// One that can be lent.
    Lendable(&'u Lendable<'id, H>),
    /// One that cannot.
    Joined(&'u Joined<'id>),
}

impl<'u, 'id, H> From<&'u UnitHandle<'id, H>> for UnitRef<'u, 'id, H> {
    fn from(unit: &'u UnitHandle<'id, H>) -> Self {
        match unit {
            UnitHandle::Lendable(unit) => Self::Lendable(unit),
            UnitHandle::Joined(unit) => Self::Joined(unit),
        }
    }
}

impl<'u, 'id, H> From<&'u Lendable<'id, H>> for UnitRef<'u, 'id, H> {
    fn from(unit: &'u Lendable<'id, H>) -> Self {
        Self::Lendable(unit)
    }
}

impl<'u, 'id, H> From<&'u Joined<'id>> for UnitRef<'u, 'id, H> {
    fn from(unit: &'u Joined<'id>) -> Self {
        Self::Joined(unit)
    }
}

/// A taken unit of either kind, to write.
#[derive(Debug)]
pub enum UnitMut<'u, 'id, H> {
    /// One that can be lent.
    Lendable(&'u mut Lendable<'id, H>),
    /// One that cannot.
    Joined(&'u mut Joined<'id>),
}

impl<'u, 'id, H> From<&'u mut UnitHandle<'id, H>> for UnitMut<'u, 'id, H> {
    fn from(unit: &'u mut UnitHandle<'id, H>) -> Self {
        match unit {
            UnitHandle::Lendable(unit) => Self::Lendable(unit),
            UnitHandle::Joined(unit) => Self::Joined(unit),
        }
    }
}

impl<'u, 'id, H> From<&'u mut Lendable<'id, H>> for UnitMut<'u, 'id, H> {
    fn from(unit: &'u mut Lendable<'id, H>) -> Self {
        Self::Lendable(unit)
    }
}

impl<'u, 'id, H> From<&'u mut Joined<'id>> for UnitMut<'u, 'id, H> {
    fn from(unit: &'u mut Joined<'id>) -> Self {
        Self::Joined(unit)
    }
}

/// What comes after a round.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rest {
    /// Nothing: the receive signal wakes.
    Signal,
    /// Another round: the ring has more and a place is free.
    Round,
}

/// How many received units a port may still hold in front of its rounds, one at least.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RingUnits(NonZeroU8);

impl RingUnits {
    /// `UNITS` of them.
    pub const fn constant<const UNITS: u8>() -> Self {
        Self(
            const {
                match NonZeroU8::new(UNITS) {
                    Some(units) => units,
                    None => panic!("a ring holds a unit at least"),
                }
            },
        )
    }

    /// `units` of them: of a port that counts them itself.
    pub const fn new(units: NonZeroU8) -> Self {
        Self(units)
    }

    /// Their number.
    pub const fn get(self) -> NonZeroU8 {
        self.0
    }
}

/// The port's primitives of a round, each taking the seal.
///
/// A place is named by the port, which makes it of an index of its own
/// [`Self::STAGING`] places, widened: so each primitive is given a place the
/// port has. A port's table has an entry for each of them always, the last
/// unit's or a [`Staged::vacant`] one, and its read answers one.
pub trait ReceivePort<'id>: PortBase<'id> {
    /// What the hardware observed of a unit.
    type Meta: RxMetadata;
    /// The owner of a taken unit's buffer, which the port alone makes, as the unit is taken.
    ///
    /// Dropped, it brings the buffer home by itself, wherever that is: a round's opening takes
    /// every buffer that came home. It says nothing of the unit's place, which is given back by a
    /// round's close, or freed by the radio's stop.
    /// Whoever keeps it for the installation's time may: it borrows nothing shorter.
    type Held: 'id;
    /// A unit lent to the network, in place.
    type Lent;
    /// The port's staging places: every unit out of the ring is in one. At
    /// most [`PLACES`], which a round's opening checks when it is built.
    const STAGING: usize;
    /// The most units that may have landed and that no round staged yet: the ring's, with
    /// those of any queue between it and the staging places. While a staging place is free, a
    /// round takes one of them at least, so what landed before a moment is read after as many units or rounds.
    const RING: RingUnits;

    /// Open a round: take every buffer that came home, and free a lent unit's place for each that
    /// has one; how many were freed.
    fn round_open(&mut self, seal: &Sealed, now: Instant) -> usize;
    /// Service the ring once: the places it staged into, in ring order. What a
    /// unit's metadata says of its key is said of the keys installed now
    /// ([`RxCryptoStatus`](crate::RxCryptoStatus)).
    fn round_service(&mut self, seal: &Sealed) -> StagedPlaces;
    /// Take the unit staged at `place`: its head and evidence stay there. `None`: no unit is
    /// staged there.
    fn round_take(&mut self, seal: &Sealed, place: Index<PLACES>) -> Option<Taken<Self::Held>>;
    /// What the unit at `place` is and the evidence of it, whoever has its octets.
    fn round_unit(&self, seal: &Sealed, place: Index<PLACES>) -> &Staged<Self::Meta>;
    /// The octets of the unit that `held` owns.
    fn round_held<'s>(&'s self, seal: &Sealed, held: &'s Self::Held) -> &'s [u8];
    /// The octets of the unit that `held` owns, to write. They are the port's, not the hardware's,
    /// from the unit's staging to its return: a write reaches no DMA in flight.
    fn round_held_mut<'s>(&'s mut self, seal: &Sealed, held: &'s mut Self::Held) -> &'s mut [u8];
    /// The octets of the unit at `place`, taken as [`Taken::Joined`].
    fn round_joined(&self, seal: &Sealed, place: Index<PLACES>) -> &[u8];
    /// The octets of the unit at `place`, taken as [`Taken::Joined`], to write.
    fn round_joined_mut(&mut self, seal: &Sealed, place: Index<PLACES>) -> &mut [u8];
    /// Lend the unit of `held`, taken from `place`, in place.
    fn round_lend(&mut self, seal: &Sealed, place: Index<PLACES>, held: Self::Held) -> Self::Lent;
    /// Close the round: the places of `back` are free, and what lies in one goes back to the ring.
    /// The buffer of one that was taken as [`Taken::Lendable`] came home before.
    fn round_close(&mut self, seal: &Sealed, back: PlaceSet) -> Rest;
}

/// A set of staging places.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct PlaceSet(u64);

impl PlaceSet {
    /// No place.
    pub const EMPTY: Self = Self(0);
    /// Every place.
    pub const ALL: Self = Self(u64::MAX);

    /// The set and `place`.
    #[must_use]
    pub const fn with(self, place: Index<PLACES>) -> Self {
        Self(self.0 | bit(place))
    }

    /// The set less `place`.
    #[must_use]
    pub const fn without(self, place: Index<PLACES>) -> Self {
        Self(self.0 & !bit(place))
    }

    /// How many are in it.
    pub const fn len(self) -> usize {
        Index::<65>::ones(self.0).get()
    }

    /// Whether none is.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether `place` is in it.
    pub const fn has(self, place: Index<PLACES>) -> bool {
        self.0 & bit(place) != 0
    }
}

/// The bit of `place`: a set has one for each.
const fn bit(place: Index<PLACES>) -> u64 {
    const {
        if PLACES > u64::BITS as usize {
            panic!("a set of places is one word");
        }
    }
    1 << place.get()
}

/// The places one service of the ring staged into, in ring order, each once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StagedPlaces {
    order: [Index<PLACES>; PLACES],
    len: u8,
}

impl StagedPlaces {
    /// No place.
    pub const EMPTY: Self = Self {
        order: [Index::FIRST; PLACES],
        len: 0,
    };

    /// One more place, in ring order. A place that is among them stays where
    /// it is: a service stages one unit into a place. So there is room for
    /// every place, and none is refused.
    pub fn push(&mut self, place: Index<PLACES>) {
        if self.places().contains(&place) {
            return;
        }
        // Fewer places than there are came before this one.
        *Index::residue(usize::from(self.len)).slot(&mut self.order) = place;
        self.len = self.len.saturating_add(1);
    }

    /// The places.
    pub fn places(&self) -> &[Index<PLACES>] {
        self.order.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

/// One round over the port's receive.
#[must_use = "a round is closed: its close returns every unit not taken"]
pub struct Round<'p, 'id, P: ReceivePort<'id>> {
    port: &'p mut P,
    seal: Sealed,
    reclaimed: usize,
    /// What the one service of the ring staged; none before the first unit is asked for.
    staged: Option<StagedPlaces>,
    /// How many of them were given.
    next: u8,
    /// The units to go back at the close: those staged and not given, and those released.
    back: PlaceSet,
    brand: Brand<'id>,
}

impl<'id, P: ReceivePort<'id> + crate::LinkCommands<'id>> Round<'_, 'id, P> {
    /// The round's port lent to the link's writes alone (a receive
    /// agreement's addition or end, a pairwise or a group key's write), for a step that
    /// a received frame asks inside the round: the view reaches none of the
    /// round's own primitives.
    pub fn link(&mut self) -> &mut impl crate::LinkCommands<'id, Caps = P::Caps> {
        &mut *self.port
    }
}

impl<'p, 'id, P: ReceivePort<'id>> Round<'p, 'id, P> {
    /// Open a round over `port`: the per-round work, once.
    pub fn open(port: &'p mut P, now: Instant) -> Self {
        const {
            if P::STAGING > PLACES {
                panic!("a round's sets have a bit for each of a port's places");
            }
        }
        let seal = Sealed::new();
        let reclaimed = port.round_open(&seal, now);
        Self {
            port,
            seal,
            reclaimed,
            staged: None,
            next: 0,
            back: PlaceSet::EMPTY,
            brand: PhantomData,
        }
    }

    /// The units the network gave back, taken at the opening.
    pub const fn reclaimed(&self) -> usize {
        self.reclaimed
    }

    /// The next staged unit, in ring order, taken from the port: the ring is serviced once a
    /// round, at the first call.
    pub fn staged(&mut self) -> Option<UnitHandle<'id, P::Held>> {
        let Self {
            port,
            seal,
            staged,
            next,
            back,
            ..
        } = self;
        let staged = staged.get_or_insert_with(|| {
            let staged = port.round_service(seal);
            for place in staged.places() {
                // One not asked for goes back at the close.
                *back = back.with(*place);
            }
            staged
        });
        let place = *staged.places().get(usize::from(*next))?;
        *next = next.saturating_add(1);
        let taken = port.round_take(seal, place)?;
        *back = back.without(place);
        let brand = PhantomData;
        Some(match taken {
            Taken::Lendable(held) => Lendable { place, held, brand }.into(),
            Taken::Joined => Joined { place, brand }.into(),
        })
    }

    /// A taken unit, read in place.
    pub fn unit<'u>(&'u self, unit: impl Into<UnitRef<'u, 'id, P::Held>>) -> Received<'u, P::Meta>
    where
        P::Held: 'u,
        'id: 'u,
    {
        let (place, bytes) = match unit.into() {
            UnitRef::Lendable(unit) => (unit.place, self.port.round_held(&self.seal, &unit.held)),
            UnitRef::Joined(unit) => (unit.place, self.port.round_joined(&self.seal, unit.place)),
        };
        let Staged { head, meta } = self.port.round_unit(&self.seal, place);
        Received { head, meta, bytes }
    }

    /// Write the Ethernet addresses of a decapsulated MSDU into a taken
    /// unit's place, once, before it is lent or copied.
    ///
    /// # Errors
    ///
    /// The addresses fall outside the unit; nothing was written.
    pub fn write_addresses<'u>(
        &'u mut self,
        unit: impl Into<UnitMut<'u, 'id, P::Held>>,
        addresses: EthernetAddresses,
    ) -> Result<(), OutsideTheUnit>
    where
        P::Held: 'u,
        'id: 'u,
    {
        let bytes = match unit.into() {
            UnitMut::Lendable(unit) => self.port.round_held_mut(&self.seal, &mut unit.held),
            UnitMut::Joined(unit) => self.port.round_joined_mut(&self.seal, unit.place),
        };
        addresses.write(bytes)
    }

    /// Lend a taken unit to the network: it keeps its place.
    pub fn lend(&mut self, unit: Lendable<'id, P::Held>) -> P::Lent {
        let Lendable {
            place,
            held,
            brand: _,
        } = unit;
        self.port.round_lend(&self.seal, place, held)
    }

    /// Release a taken unit: its buffer is home now, its place is free at the close.
    pub fn release(&mut self, unit: impl Into<UnitHandle<'id, P::Held>>) {
        self.back = self.back.with(unit.into().place());
    }

    /// Close the round: one return of everything not taken or released.
    pub fn close(self) -> Rest {
        let Self {
            port, seal, back, ..
        } = self;
        port.round_close(&seal, back)
    }
}

#[cfg(test)]
mod tests;
