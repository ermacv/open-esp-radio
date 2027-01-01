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
use oer_portable_values_counter::Reading;
use oer_protocols_ieee80211_wire::frame::{
    DecodedHeader, FrameControl, FrameControlFields, FrameType,
};

use crate::Signal;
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
    #[inline]
    #[optimize(speed)] pub fn of(decoded: &DecodedHeader<'_>, frame: &[u8]) -> Option<Self> {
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
    /// A data frame sealed under a key that the port lacks, to the interface whose rule asks for these
    /// ([`ReceiveRule::Keyless`](crate::ReceiveRule::Keyless)): its header alone. Its unit has no octets, and nothing of the
    /// header is vouched for: it may be forged, and a client's own.
    Keyless(RxHeader),
}

impl RxHead {
    /// What stands where no unit was read yet.
    const NOTHING: Self = Self::Control(FrameControlFields::from_bytes([0; 2]));

    /// The class of `frame`, as [`Self::read`] has it.
    pub fn of(frame: &[u8]) -> Option<Self> {
        let mut head = Self::NOTHING;
        head.read(frame)?;
        Some(head)
    }

    /// Say here, where the unit's record lies, what `frame` is: `None` for a frame that is neither,
    /// which the port counts and gives back to the ring at its staging, as a frame
    /// the air damaged. Of one the record says nothing new.
    #[inline]
    #[optimize(speed)] pub fn read(&mut self, frame: &[u8]) -> Option<()> {
        if let Some(decoded) = DecodedHeader::decode(frame)
            && let Some(header) = RxHeader::of(&decoded, frame)
        {
            *self = Self::Frame(header);
            return Some(());
        }
        let (&control, _) = frame.split_first_chunk::<2>()?;
        let control = FrameControlFields::from_bytes(control);
        if control.version() != 0 || control.kind() != FrameType::Control {
            return None;
        }
        *self = Self::Control(control);
        Some(())
    }

    /// What was read is the first octets of a frame whose key the port lacks: `None` for one that is no protected data frame.
    /// It is a step behind [`Self::read`], so that the header is decoded at one place.
    #[cold]
    pub fn without_key(&mut self) -> Option<()> {
        match *self {
            Self::Frame(header) if header.control.is_data() && header.control.protected() => {
                *self = Self::Keyless(header);
                Some(())
            }
            Self::Frame(_) | Self::Control(_) | Self::Keyless(_) => None,
        }
    }

    /// The decoded header of a data or a management frame that came whole.
    #[optimize(speed)] pub const fn header(&self) -> Option<&RxHeader> {
        match self {
            Self::Frame(header) => Some(header),
            Self::Control(_) | Self::Keyless(_) => None,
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
            head: RxHead::NOTHING,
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

/// What the port gives of a staged unit as it is taken: the owner of its octets, and who may be
/// lent it.
#[derive(Debug)]
pub enum Taken<H> {
    /// Whoever takes units.
    Lendable(H),
    /// The controller, and the network never: it lies in the last of the port's places of its kind.
    Last(H),
}

/// A taken unit that can be lent to the network: its place, and the owner of its octets.
///
/// Its head and its evidence stay in the port's table, its octets are read through the owner. One
/// that is dropped brings its memory home by itself, and nobody learns
/// whose place that was: the place stays taken until the radio's stop, which frees it.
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

/// A taken unit that the network is not lent.
///
/// It lies in the last of the few places that a unit over several buffers is joined in: lent, it would
/// come back when the network pleases, and until then the port leaves the next such unit in the ring,
/// and what is behind it. The engine copies it, over as many rounds as the network needs for its
/// MSDUs, and bounds how long; and it gives it back at once where the ring stands for it
/// ([`Round::stands`]). The controller, which gives back what it read at once, may be lent it.
#[must_use = "a taken unit is released: dropped, it leaves its place taken until the stop"]
#[derive(Debug)]
pub struct Last<'id, H> {
    place: Index<PLACES>,
    held: H,
    brand: Brand<'id>,
}

/// A unit the engine took.
#[must_use = "a taken unit is released or lent"]
#[derive(Debug)]
pub enum UnitHandle<'id, H> {
    /// It can be lent to the network.
    Lendable(Lendable<'id, H>),
    /// It cannot.
    Last(Last<'id, H>),
}

impl<H> UnitHandle<'_, H> {
    /// The unit's place.
    pub const fn place(&self) -> Index<PLACES> {
        match self {
            Self::Lendable(unit) => unit.place,
            Self::Last(unit) => unit.place,
        }
    }
}

impl<'id, H> From<Lendable<'id, H>> for UnitHandle<'id, H> {
    fn from(unit: Lendable<'id, H>) -> Self {
        Self::Lendable(unit)
    }
}

impl<'id, H> From<Last<'id, H>> for UnitHandle<'id, H> {
    fn from(unit: Last<'id, H>) -> Self {
        Self::Last(unit)
    }
}

/// A taken unit of either kind, to read.
#[derive(Debug)]
pub struct UnitRef<'u, 'id, H> {
    place: Index<PLACES>,
    held: &'u H,
    brand: Brand<'id>,
}

impl<'u, 'id, H> From<&'u UnitHandle<'id, H>> for UnitRef<'u, 'id, H> {
    fn from(unit: &'u UnitHandle<'id, H>) -> Self {
        match unit {
            UnitHandle::Lendable(unit) => unit.into(),
            UnitHandle::Last(unit) => unit.into(),
        }
    }
}

impl<'u, 'id, H> From<&'u Lendable<'id, H>> for UnitRef<'u, 'id, H> {
    fn from(Lendable { place, held, brand }: &'u Lendable<'id, H>) -> Self {
        Self {
            place: *place,
            held,
            brand: *brand,
        }
    }
}

impl<'u, 'id, H> From<&'u Last<'id, H>> for UnitRef<'u, 'id, H> {
    fn from(Last { place, held, brand }: &'u Last<'id, H>) -> Self {
        Self {
            place: *place,
            held,
            brand: *brand,
        }
    }
}

/// The units that the port joined of several buffers, each count saturating.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct JoinedUnits {
    /// Those of two.
    pub two: u16,
    /// Those of three.
    pub three: u16,
    /// Those of either that were lent, to the network or the controller.
    pub lent: u16,
}

/// Counts [`MacCounts::spoiled`].
pub enum SpoiledFrames {}
/// Counts [`MacCounts::without_a_buffer`].
pub enum FramesWithoutABuffer {}
/// Counts [`MacCounts::overflows`].
pub enum StoreOverflows {}

/// Where the MAC's own counters of what it received and did not give stand. Each has sixteen bits and goes on from
/// its last value to zero, so one reading says nothing: the reader takes the difference of two ([`Reading::since`]), often
/// enough that no counter goes round between them. They are of one run of the MAC, whose start has them
/// at any value: two readings with a stop between them have no difference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacCounts {
    /// The frames whose FCS was wrong.
    pub spoiled: Reading<SpoiledFrames, u16>,
    /// Those that found no buffer.
    pub without_a_buffer: Reading<FramesWithoutABuffer, u16>,
    /// How often the store within the MAC, before the buffers, was full.
    pub overflows: Reading<StoreOverflows, u16>,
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
    /// The owner of a taken unit's octets, which the port alone makes, as the unit is taken.
    ///
    /// Dropped, it brings their memory home by itself, wherever that is: a round's opening takes
    /// all that came home. It says nothing of the unit's place, which is given back by a
    /// round's close, or freed by the radio's stop.
    /// Whoever keeps it for the installation's time may: it borrows nothing shorter.
    type Held: 'id;
    /// A unit lent out of its round, in place: its octets are the MPDU's, from its header to the end
    /// of its body. Dropped, it comes home by itself, wherever that is.
    type Lent: AsRef<[u8]>;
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
    /// Service the ring once, the places it staged into written in `staged`, in ring order. What a
    /// unit's metadata says of its key is said of the keys installed now
    /// ([`RxCryptoStatus`](crate::RxCryptoStatus)).
    fn round_service(&mut self, seal: &Sealed, staged: &mut StagedPlaces);
    /// Whether the ring stands, behind the service of this round, for a unit over several buffers that has no
    /// place: every one is out, and no unit comes from the ring until one of them is back. Raised for that
    /// alone: a port that cannot tell says nothing.
    fn round_stands(&mut self, seal: &Sealed) -> Signal;
    /// Take the unit staged at `place`: its head and evidence stay there. `None`: no unit is
    /// staged there.
    fn round_take(&mut self, seal: &Sealed, place: Index<PLACES>) -> Option<Taken<Self::Held>>;
    /// What the unit at `place` is and the evidence of it, whoever has its octets.
    fn round_unit(&self, seal: &Sealed, place: Index<PLACES>) -> &Staged<Self::Meta>;
    /// The octets of the unit that `held` owns, taken from `place`.
    fn round_held<'s>(
        &'s self,
        seal: &Sealed,
        place: Index<PLACES>,
        held: &'s Self::Held,
    ) -> &'s [u8];
    /// Lend the unit of `held`, taken from `place`, in place.
    fn round_lend(&mut self, seal: &Sealed, place: Index<PLACES>, held: Self::Held) -> Self::Lent;
    /// Close the round: the places of `back` are free, and what lies in one goes back to the ring.
    /// The memory of one that was taken came home before.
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
    #[optimize(speed)] pub const fn with(self, place: Index<PLACES>) -> Self {
        Self(self.0 | bit(place))
    }

    /// The places of either.
    #[must_use]
    #[optimize(speed)] pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The set less `place`.
    #[must_use]
    #[optimize(speed)] pub const fn without(self, place: Index<PLACES>) -> Self {
        Self(self.0 & !bit(place))
    }

    /// How many are in it.
    #[optimize(speed)] pub const fn len(self) -> usize {
        Index::<65>::ones(self.0).get()
    }

    /// Whether none is.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The first place that is not in it; `None`: each is.
    #[optimize(speed)] pub const fn first_out(self) -> Option<Index<PLACES>> {
        match Index::new(Index::<65>::trailing_ones(self.0).get()) {
            Ok(place) => Some(place),
            Err(_) => None,
        }
    }

    /// Whether `place` is in it.
    #[optimize(speed)] pub const fn has(self, place: Index<PLACES>) -> bool {
        self.0 & bit(place) != 0
    }
}

/// The bit of `place`: a set has one for each.
#[optimize(speed)] const fn bit(place: Index<PLACES>) -> u64 {
    const {
        if PLACES > u64::BITS as usize {
            panic!("a set of places is one word");
        }
    }
    1 << place.get()
}

/// The places one service of the ring staged into, in ring order, each once. It lies in its round,
/// and the port writes it there.
#[derive(Debug, Eq, PartialEq)]
pub struct StagedPlaces {
    /// An octet each: a place is one of [`PLACES`].
    order: [u8; PLACES],
    all: PlaceSet,
}

impl StagedPlaces {
    /// No place.
    pub const EMPTY: Self = Self {
        order: [0; PLACES],
        all: PlaceSet::EMPTY,
    };

    /// One more place, in ring order. A place that is among them stays where
    /// it is: a service stages one unit into a place. So there is room for
    /// every place, and none is refused.
    #[optimize(speed)] pub fn push(&mut self, place: Index<PLACES>) {
        if self.all.has(place) {
            return;
        }
        // Fewer places than there are came before this one.
        *Index::<PLACES>::residue(self.all.len()).slot(&mut self.order) = place.to_u8();
        self.all = self.all.with(place);
    }

    /// How many there are.
    #[optimize(speed)] pub const fn len(&self) -> usize {
        self.all.len()
    }

    /// Whether there is none.
    pub const fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The one that `before` came before; `None`: no more came.
    #[optimize(speed)] pub fn at(&self, before: u8) -> Option<Index<PLACES>> {
        match Index::<PLACES>::new(before.into()) {
            Ok(at) if at.get() < self.len() => Some(Index::residue(at.read(&self.order).into())),
            // Behind the last.
            Ok(_) | Err(_) => None,
        }
    }
}

/// Whether a round serviced the ring.
enum Ring {
    /// No unit was asked for yet.
    Unread,
    /// The places that its one service staged into.
    Read(StagedPlaces),
}

/// One round over the port's receive.
#[must_use = "a round is closed: its close returns every unit not taken"]
pub struct Round<'p, 'id, P: ReceivePort<'id>> {
    port: &'p mut P,
    seal: Sealed,
    reclaimed: usize,
    ring: Ring,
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
    #[optimize(speed)] pub fn link(&mut self) -> &mut impl crate::LinkCommands<'id, Caps = P::Caps> {
        &mut *self.port
    }
}

impl<'p, 'id, P: ReceivePort<'id>> Round<'p, 'id, P> {
    /// Open a round over `port`: the per-round work, once.
    #[optimize(speed)] pub fn open(port: &'p mut P, now: Instant) -> Self {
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
            ring: Ring::Unread,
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
    #[optimize(speed)] pub fn staged(&mut self) -> Option<UnitHandle<'id, P::Held>> {
        let Self {
            port,
            seal,
            ring,
            next,
            back,
            ..
        } = self;
        let mut first = false;
        let staged = loop {
            match ring {
                // The port writes them where they stay.
                Ring::Unread => {
                    *ring = Ring::Read(StagedPlaces::EMPTY);
                    first = true;
                }
                Ring::Read(staged) => {
                    if first {
                        port.round_service(seal, staged);
                        // One not asked for goes back at the close.
                        *back = back.union(staged.all);
                    }
                    break staged;
                }
            }
        };
        let place = staged.at(*next)?;
        *next = next.saturating_add(1);
        let taken = port.round_take(seal, place)?;
        *back = back.without(place);
        let brand = PhantomData;
        Some(match taken {
            Taken::Lendable(held) => Lendable { place, held, brand }.into(),
            Taken::Last(held) => Last { place, held, brand }.into(),
        })
    }

    /// Whether the ring stands for a unit over several buffers that has no place: one that waits in the
    /// last of them ([`UnitHandle::Last`]) stops all that is received. Quiet before the ring was serviced.
    #[optimize(speed)] pub fn stands(&mut self) -> Signal {
        match self.ring {
            Ring::Read(_) => self.port.round_stands(&self.seal),
            Ring::Unread => Signal::Quiet,
        }
    }

    /// A taken unit, read in place.
    #[optimize(speed)] pub fn unit<'u>(&'u self, unit: impl Into<UnitRef<'u, 'id, P::Held>>) -> Received<'u, P::Meta>
    where
        P::Held: 'u,
        'id: 'u,
    {
        let UnitRef { place, held, .. } = unit.into();
        let bytes = self.port.round_held(&self.seal, place, held);
        let Staged { head, meta } = self.port.round_unit(&self.seal, place);
        Received { head, meta, bytes }
    }

    /// Lend a taken unit to the network: it keeps its place.
    #[optimize(speed)] pub fn lend(&mut self, unit: Lendable<'id, P::Held>) -> P::Lent {
        let Lendable {
            place,
            held,
            brand: _,
        } = unit;
        self.port.round_lend(&self.seal, place, held)
    }

    /// Lend a taken unit to the controller, of either kind: it keeps its place.
    pub fn lend_to_controller(&mut self, unit: UnitHandle<'id, P::Held>) -> P::Lent {
        let (UnitHandle::Lendable(Lendable { place, held, .. })
        | UnitHandle::Last(Last { place, held, .. })) = unit;
        self.port.round_lend(&self.seal, place, held)
    }

    /// Release a taken unit: its buffer is home now, its place is free at the close.
    pub fn release(&mut self, unit: impl Into<UnitHandle<'id, P::Held>>) {
        self.back = self.back.with(unit.into().place());
    }

    /// Close the round: one return of everything not taken or released.
    #[optimize(speed)] pub fn close(self) -> Rest {
        let Self {
            port, seal, back, ..
        } = self;
        port.round_close(&seal, back)
    }
}

#[cfg(test)]
mod tests;
