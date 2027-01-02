//! Blocks of stack memory, moved by value, and the brand of one core.

use crate::brand::{Brand, NetworkClaim};
use crate::dns::NoNames;
use crate::groups::NoGroups;
use crate::interface::Mtu;
use crate::loans::{Loans, LoansBack};
use crate::machine::SentTo;
use crate::serial::Serials;
use core::cell::Cell;
use core::marker::PhantomData;
use core::mem::{MaybeUninit, offset_of, replace};
use oer_portable_memory_hand_over::one_context::Bell;
use oer_protocols_network_contracts_ethernet::{CopyPlace, NoPlace};

use oer_portable_values_bounded::{Index, Length, copy};
use oer_protocols_ieee802_wire::ethernet;
use oer_protocols_network_wire::{
    checksum::Checksum, ip::IPV4_HEADER_LEN, tcp, udp_frame::UDP_FRAME_HEADERS,
};

/// Who a value belongs to: a brand no other network shares. Invariant, so no
/// subtyping between two brands carries a value from one to the other.
pub(crate) type Tag<B> = PhantomData<fn(B) -> B>;

/// The right to make a core of brand `B`: one, which
/// [`claim`] gives. It carries the last serial given, so a later run of the core gives none
/// of the old ones again and an old handle stays stale.
#[derive(Debug)]
pub struct CoreBrand<B, N = NoNames, G = NoGroups> {
    pub(crate) brand: Tag<B>,
    pub(crate) serial: Serials,
    /// What the core asks names with ([`CoreBrand::with_names`]).
    pub(crate) names: N,
    /// The places of its sockets' memberships ([`CoreBrand::with_groups`]).
    pub(crate) groups: G,
}

/// What a brand's claim gives: its one pool and the right to its core.
pub type Claimed<'m, B, const SIZE: usize, const BLOCKS: usize> =
    (NewPool<'m, B, SIZE, BLOCKS>, CoreBrand<B>);

/// Give `storage` to the brand `right` was made for, and take the right: it
/// is the brand's only one, and only `claim` makes a
/// [`CoreBrand`], so one brand has one pool and one core. The
/// storage is the pool's for as long as it lasts: a second pool over it does
/// not compile, with the first gone either:
///
/// ```compile_fail,E0499
/// # use oer_protocols_network_core::{BlockStorage, Brand, NetworkClaim, claim};
/// fn twice<A: Brand, B: Brand>(first: NetworkClaim<A>, second: NetworkClaim<B>) {
///     let mut storage = BlockStorage::<64, 1>::uninit();
///     drop(claim(first, &mut storage));
///     drop(claim(second, &mut storage));
/// }
/// ```
///
/// The same with a storage for each compiles:
///
/// ```
/// # use oer_protocols_network_core::{BlockStorage, Brand, NetworkClaim, claim};
/// fn each<A: Brand, B: Brand>(first: NetworkClaim<A>, second: NetworkClaim<B>) {
///     let mut storage = BlockStorage::<64, 1>::uninit();
///     let mut other = BlockStorage::<64, 1>::uninit();
///     drop(claim(first, &mut storage));
///     drop(claim(second, &mut other));
/// }
/// ```
pub fn claim<'m, B: Brand, const SIZE: usize, const BLOCKS: usize>(
    right: NetworkClaim<B>,
    storage: &'m mut BlockStorage<'m, SIZE, BLOCKS>,
) -> Claimed<'m, B, SIZE, BLOCKS> {
    let NetworkClaim { brand } = right;
    (
        NewPool(Pool::new(storage)),
        CoreBrand {
            brand,
            serial: Serials::new(),
            names: NoNames,
            groups: NoGroups,
        },
    )
}

/// A brand's pool as [`claim`] gives it: every block of it is home, and `NAMED` of its groups have
/// their names.
#[derive(Debug)]
#[must_use = "a brand has one pool"]
pub struct NewPool<'m, B, const SIZE: usize, const BLOCKS: usize, const NAMED: usize = 0>(
    Pool<'m, B, SIZE>,
);

impl<'m, B, const SIZE: usize, const BLOCKS: usize> NewPool<'m, B, SIZE, BLOCKS> {
    /// The pool, with a group for each of `limits`, of at most so many blocks. They are the
    /// composition's for as long as the pool is, whichever core has it, and here is where they are
    /// named, once:
    ///
    /// ```compile_fail,E0599
    /// # use oer_protocols_network_core::NewPool;
    /// fn twice(pool: NewPool<'_, (), 64, 8>) {
    ///     let (pool, _) = pool.groups([2]);
    ///     let _more = pool.groups([1]);
    /// }
    /// ```
    ///
    /// A pool keeps [`GROUPS`], two of which are every pool's, so more than the rest do not build:
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_network_core::NewPool;
    /// fn seven(pool: NewPool<'_, (), 64, 8>) {
    ///     let _seven = pool.groups([1; 7]);
    /// }
    /// # let _: fn(NewPool<'_, (), 64, 8>) = seven;
    /// ```
    ///
    /// Six do:
    ///
    /// ```
    /// # use oer_protocols_network_core::NewPool;
    /// fn six(pool: NewPool<'_, (), 64, 8>) {
    ///     let _six = pool.groups([1; 6]);
    /// }
    /// # let _: fn(NewPool<'_, (), 64, 8>) = six;
    /// ```
    pub fn groups<const NAMED: usize>(
        self,
        limits: [usize; NAMED],
    ) -> (NewPool<'m, B, SIZE, BLOCKS, NAMED>, [Group<B>; NAMED]) {
        const {
            if NAMED > SHARED.get() {
                panic!("a pool has no more groups than it can keep");
            }
        };
        let Self(mut pool) = self;
        let groups = Index::<NAMED>::array().map(|named| Group {
            index: named.widen(),
            brand: PhantomData,
        });
        for (group, limit) in groups.iter().zip(limits) {
            group.index.slot(&mut pool.groups).limit = limit;
        }
        (NewPool(pool), groups)
    }
}

impl<'m, B, const SIZE: usize, const BLOCKS: usize, const NAMED: usize>
    NewPool<'m, B, SIZE, BLOCKS, NAMED>
{
    /// The pool, which keeps no block for streams.
    pub fn plain(self) -> Pool<'m, B, SIZE> {
        self.0
    }

    /// The pool, which keeps `blocks` for the streams' group, whoever asks first: another group
    /// takes only what is free beyond those it has not taken yet. So a
    /// connection never lacks what its bounds allow, and an announced window
    /// is memory that is there.
    ///
    /// More than it has are all it has. Nothing of it is out, so nothing refuses.
    pub fn keeping(self, blocks: usize) -> Pool<'m, B, SIZE> {
        let Self(mut pool) = self;
        pool.streams = blocks.min(BLOCKS);
        pool
    }
}

/// A pool's storage: the places of its blocks, and their way home. It holds nothing until a
/// pool claims it: the pool makes each block where it lies, so no storage is ever built
/// elsewhere and moved in, and it may lie in memory the boot zeroes.
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct BlockStorage<'m, const SIZE: usize, const BLOCKS: usize> {
    home: MaybeUninit<Homeward<'m, SIZE>>,
    places: [MaybeUninit<Placed<'m, SIZE>>; BLOCKS],
}

impl<const SIZE: usize, const BLOCKS: usize> BlockStorage<'_, SIZE, BLOCKS> {
    /// Nothing yet.
    #[must_use]
    pub const fn uninit() -> Self {
        Self {
            home: MaybeUninit::uninit(),
            places: [const { MaybeUninit::uninit() }; BLOCKS],
        }
    }
}

/// The way home of a pool's blocks and loans: whoever lets one go leaves it here, and the pool
/// takes it at its next look ([`Pool::take_home`]). A place brings its own link, so there is
/// room for every one.
///
/// All who hold a block are tasks of the pool's executor: nobody meets another half way.
struct Homeward<'m, const SIZE: usize> {
    came: Cell<Chain<'m, SIZE>>,
    /// The loans beside them, and the bell of both.
    loans: LoansBack,
}

impl<const SIZE: usize> core::fmt::Debug for Homeward<'_, SIZE> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Homeward")
    }
}

impl<const SIZE: usize> Homeward<'_, SIZE> {
    const fn new() -> Self {
        Self {
            came: Cell::new(Chain::End),
            loans: LoansBack::new(),
        }
    }
}

/// What lies before a segment's text in its frame. Options add whole words (RFC 9293, 3.1,
/// "Data Offset").
const TCP_FRAME_HEADERS: usize = ethernet::HEADER_LEN + IPV4_HEADER_LEN + tcp::HEADER_LEN;

/// What lies in a place: a block's octets, and what the block and its pool know
/// of it. The pool has it while the block is free, and the block while it is
/// out.
///
/// Its octets begin two off a word, as a datagram's data and a segment's text
/// do behind their headers in a frame that begins on one. So the copy that sums
/// ([`Checksum::copied`](oer_protocols_network_wire::checksum::Checksum::copied))
/// goes by words both ways.
#[derive(Debug)]
#[repr(C)]
struct Placed<'m, const SIZE: usize> {
    link: Link<'m, SIZE>,
    /// The block's [`Span`], set when it is taken and read by it. Its last field lies apart, so
    /// that nothing is between it and the octets.
    length: Length<SIZE>,
    group: Index<GROUPS>,
    to: SentTo,
    begins: u16,
    bytes: [u8; SIZE],
}

/// What a block holds of its octets.
#[derive(Clone, Copy, Debug)]
struct Span<const SIZE: usize> {
    length: Length<SIZE>,
    /// The group the block counts toward.
    group: Index<GROUPS>,
    /// How far on the octets that the block holds begin: behind the headers of a packet that was
    /// copied in whole, at the first otherwise. Of two octets, it also puts the block's own where
    /// they lie in their word.
    begins: u16,
}

impl<const SIZE: usize> Span<SIZE> {
    const NOTHING: Self = Self::of(SHARED);

    /// Nothing, for `group`.
    const fn of(group: Index<GROUPS>) -> Self {
        Self {
            length: Length::ZERO,
            group,
            begins: 0,
        }
    }
}

impl<const SIZE: usize> Placed<'_, SIZE> {
    const fn span(&self) -> Span<SIZE> {
        Span {
            length: self.length,
            group: self.group,
            begins: self.begins,
        }
    }

    const fn holds(&mut self, span: Span<SIZE>) {
        Span {
            length: self.length,
            group: self.group,
            begins: self.begins,
        } = span;
    }

    /// The octets lie in their word as what they hold lies in a frame's.
    const AS_IN_A_FRAME: () = {
        let word = align_of::<u32>();
        let place = offset_of!(Self, bytes);
        if !align_of::<Self>().is_multiple_of(word)
            || !place.abs_diff(UDP_FRAME_HEADERS).is_multiple_of(word)
            || !place.abs_diff(TCP_FRAME_HEADERS).is_multiple_of(word)
        {
            panic!("a block's octets lie in their word as a frame's text does");
        }
    };
}

/// Whether a place is on its pool's chain of free ones.
#[derive(Debug)]
enum Link<'m, const SIZE: usize> {
    /// Off it: a block holds the place, or no pool has it yet.
    Off,
    /// On it, with the chain behind it.
    On(Chain<'m, SIZE>),
}

/// Free places, each holding those behind it.
#[derive(Debug)]
enum Chain<'m, const SIZE: usize> {
    End,
    Head(&'m mut Placed<'m, SIZE>),
}

impl<'m, const SIZE: usize> Chain<'m, SIZE> {
    /// Put `place` first.
    fn push(&mut self, place: &'m mut Placed<'m, SIZE>) {
        place.link = Link::On(replace(self, Self::End));
        *self = Self::Head(place);
    }

    /// Take the first place, if there is one.
    fn pop(&mut self) -> Option<&'m mut Placed<'m, SIZE>> {
        let Self::Head(place) = replace(self, Self::End) else {
            return None;
        };
        if let Link::On(behind) = replace(&mut place.link, Link::Off) {
            *self = behind;
        }
        Some(place)
    }
}

/// A pool's free places and how many they are: each is put and taken here alone, and counted as it is.
#[derive(Debug)]
struct Free<'m, const SIZE: usize> {
    places: Chain<'m, SIZE>,
    count: usize,
}

impl<'m, const SIZE: usize> Free<'m, SIZE> {
    const NONE: Self = Self {
        places: Chain::End,
        count: 0,
    };

    fn push(&mut self, place: &'m mut Placed<'m, SIZE>) {
        self.places.push(place);
        self.count = self.count.saturating_add(1);
    }

    fn pop(&mut self) -> Option<&'m mut Placed<'m, SIZE>> {
        let place = self.places.pop()?;
        self.count = self.count.saturating_sub(1);
        Some(place)
    }

    const fn count(&self) -> usize {
        self.count
    }
}

/// One block of stack memory and the octets it holds: the handle of its place. Let go, wherever
/// that is, it goes home to its pool.
///
/// It stays on its pool's executor, as its way home does:
///
/// ```compile_fail,E0277
/// fn carried(_: impl Send) {}
/// fn away<B>(block: oer_protocols_network_core::Block<'static, B, 64>) {
///     carried(block);
/// }
/// ```
#[derive(Debug)]
pub struct Block<'m, B, const SIZE: usize> {
    /// `None` only inside `drop`, which gives it away.
    place: Option<&'m mut Placed<'m, SIZE>>,
    home: &'m Homeward<'m, SIZE>,
    brand: Tag<B>,
}

impl<B, const SIZE: usize> Drop for Block<'_, B, SIZE> {
    fn drop(&mut self) {
        #[expect(
            clippy::disallowed_methods,
            reason = "its destructor gives the place away"
        )]
        if let Some(place) = self.place.take() {
            let mut came = self.home.came.replace(Chain::End);
            came.push(place);
            self.home.came.set(came);
            self.home.loans.bell().ring();
        }
    }
}

impl<B, const SIZE: usize> Block<'_, B, SIZE> {
    /// What it holds of its octets, and all of them: none without a place, which no holder can
    /// find. This and [`Self::holds`] are where that is asked.
    fn view(&self) -> (Span<SIZE>, &[u8]) {
        self.place
            .as_ref()
            .map_or((Span::NOTHING, &[]), |place| (place.span(), &place.bytes))
    }

    /// It holds `span` from here on, of these octets.
    fn holds(&mut self, span: Span<SIZE>) -> &mut [u8] {
        self.place.as_mut().map_or(&mut [], |place| {
            place.holds(span);
            &mut place.bytes
        })
    }

    /// The group this block counts toward.
    pub fn group(&self) -> Group<B> {
        let (Span { group, .. }, _) = self.view();
        Group {
            index: group,
            brand: PhantomData,
        }
    }

    /// The whole block, to fill.
    pub fn space(&mut self) -> &mut [u8] {
        let (span, _) = self.view();
        self.holds(Span { begins: 0, ..span })
    }

    /// Say how many octets the block holds.
    ///
    /// # Errors
    /// `length` passes the block; what it held stays.
    pub fn set_length(&mut self, length: usize) -> Result<(), BlockTooShort> {
        let length = Length::new(length).map_err(|_| BlockTooShort)?;
        self.hold(length);
        Ok(())
    }

    /// Say how many octets the block holds, a length already checked.
    pub(crate) fn hold(&mut self, length: Length<SIZE>) {
        let (span, _) = self.view();
        self.holds(Span { length, ..span });
    }

    /// How many octets the block holds.
    pub(crate) fn length(&self) -> Length<SIZE> {
        self.view().0.length
    }

    /// The octets the block holds.
    pub fn octets(&self) -> &[u8] {
        let (Span { begins, length, .. }, bytes) = self.view();
        // `narrow` made the two, inside of the block.
        bytes
            .get(usize::from(begins)..)
            .and_then(|held| held.get(..length.get()))
            .map_or(&[], |held| held)
    }

    /// Fill the block from `octets`.
    ///
    /// # Errors
    /// `octets` do not fit; the block stays as it was.
    pub fn fill(&mut self, octets: &[u8]) -> Result<(), BlockTooShort> {
        let length = Length::new(octets.len()).map_err(|_| BlockTooShort)?;
        let (span, _) = self.view();
        let bytes = self.holds(Span {
            length,
            begins: 0,
            ..span
        });
        copy(bytes.get_mut(..length.get()).unwrap_or(&mut []), octets);
        Ok(())
    }

    /// [`Self::fill`], and `sum` with the octets added: both in one pass over them.
    ///
    /// # Errors
    /// `octets` do not fit; the block stays as it was.
    pub(crate) fn fill_summed(
        &mut self,
        octets: &[u8],
        sum: Checksum,
    ) -> Result<Checksum, BlockTooShort> {
        let length = Length::new(octets.len()).map_err(|_| BlockTooShort)?;
        let (span, _) = self.view();
        let bytes = self.holds(Span {
            length,
            begins: 0,
            ..span
        });
        sum.copied(octets, bytes).map_err(|_| BlockTooShort)
    }

    /// It has a datagram that was sent `to` them.
    pub(crate) const fn came(&mut self, to: SentTo) {
        if let Some(place) = &mut self.place {
            place.to = to;
        }
    }

    /// To whom the datagram was sent that it had last.
    pub(crate) fn came_to(&self) -> SentTo {
        let place = self.place.as_ref();
        place.map_or(SentTo::Us, |place| place.to)
    }

    /// The block holds `length` octets from its `begins`th on.
    ///
    /// # Errors
    /// They pass the block; what it held stays.
    pub(crate) fn narrow(&mut self, begins: usize, length: usize) -> Result<(), BlockTooShort> {
        let end = begins.checked_add(length).filter(|end| *end <= SIZE);
        let (Some(_), Ok(begins), Ok(length)) = (end, u16::try_from(begins), Length::new(length))
        else {
            return Err(BlockTooShort);
        };
        let (span, _) = self.view();
        self.holds(Span {
            begins,
            length,
            ..span
        });
        Ok(())
    }
}

/// Blocks on their way from one end to another of the executor, in the order they were put. Each
/// brings its own link, so there is room for every one: nothing is refused.
///
/// An end puts on one chain, last first, and the other turns that round when its own is empty, so
/// a block is moved twice, a word each time.
pub struct BlockLane<'m, B, const SIZE: usize> {
    under_way: Cell<UnderWay<'m, SIZE>>,
    brand: Tag<B>,
}

/// What lies in a lane.
enum UnderWay<'m, const SIZE: usize> {
    Nothing,
    Some {
        /// Every one's: a brand has one pool.
        home: &'m Homeward<'m, SIZE>,
        /// The last that was put is first.
        put: Chain<'m, SIZE>,
        /// Before those, the first that was put first.
        next: Chain<'m, SIZE>,
    },
}

impl<'m, B, const SIZE: usize> BlockLane<'m, B, SIZE> {
    /// Nothing is in it.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            under_way: Cell::new(UnderWay::Nothing),
            brand: PhantomData,
        }
    }

    /// `block` goes behind all that are in it.
    pub fn put(&self, mut block: Block<'m, B, SIZE>) {
        let home = block.home;
        #[expect(
            clippy::disallowed_methods,
            reason = "the place goes on in the lane, ahead of the destructor that would give it to the pool"
        )]
        let Some(place) = block.place.take() else {
            return;
        };
        let (mut put, next) = match self.under_way.replace(UnderWay::Nothing) {
            UnderWay::Nothing => (Chain::End, Chain::End),
            UnderWay::Some { put, next, .. } => (put, next),
        };
        put.push(place);
        self.under_way.set(UnderWay::Some { home, put, next });
    }

    /// The first that was put, if one is in it.
    pub fn take(&self) -> Option<Block<'m, B, SIZE>> {
        let UnderWay::Some {
            home,
            mut put,
            mut next,
        } = self.under_way.replace(UnderWay::Nothing)
        else {
            return None;
        };
        if let Chain::End = next {
            while let Some(place) = put.pop() {
                next.push(place);
            }
        }
        let place = next.pop()?;
        if !matches!((&put, &next), (Chain::End, Chain::End)) {
            self.under_way.set(UnderWay::Some { home, put, next });
        }
        Some(Block {
            place: Some(place),
            home,
            brand: PhantomData,
        })
    }
}

impl<B, const SIZE: usize> Default for BlockLane<'_, B, SIZE> {
    fn default() -> Self {
        Self::new()
    }
}

/// What is in it goes home.
impl<B, const SIZE: usize> Drop for BlockLane<'_, B, SIZE> {
    fn drop(&mut self) {
        while self.take().is_some() {}
    }
}

/// A block that a port has, to copy a received packet into: its place, without its way home, so it goes to
/// whatever level the port copies on.
///
/// ```
/// fn carried(_: impl Send) {}
/// fn away<B>(place: oer_protocols_network_core::Away<'static, B, 64>) {
///     carried(place);
/// }
/// ```
///
/// **One that is let go is lost to its pool for good**: only [`PlaceOfBlocks::into_block`] makes a block of it
/// again. So whoever has one gives it on, and those who may have one are a closed set, whose every member has
/// room for all that are out:
///
/// - the lanes between the two ends of a port: the places on their way to the end that copies, the frames
///   that were copied, and the places that come home empty;
/// - the end that copies: the places that it holds for the next frames;
/// - the end of the network: the copied frame that is next;
/// - the turn of the network's owner that gives it or takes it.
///
/// An end lies in its place for the program's life. A network that ends leaves its port the places, for its
/// next run; who takes the port down has each back ([`FrameSource::poll_home`]).
///
/// [`FrameSource::poll_home`]: oer_protocols_network_contracts_ethernet::FrameSource::poll_home
#[derive(Debug)]
#[must_use = "a place that is let go is lost to its pool"]
pub struct Away<'m, B, const SIZE: usize> {
    place: &'m mut Placed<'m, SIZE>,
    brand: Tag<B>,
}

impl<B, const SIZE: usize> CopyPlace for Away<'_, B, SIZE> {
    const OCTETS: usize = SIZE;

    fn octets(&mut self) -> &mut [u8] {
        &mut self.place.bytes
    }
}

/// What a port copies into, of a network with blocks of `SIZE`: the place of one of them, or nothing.
pub trait PlaceOfBlocks<'m, B, const SIZE: usize>: CopyPlace + Sized {
    /// The place that `next` gives; none is asked for where there is no such place.
    fn of(next: impl FnOnce() -> Option<Away<'m, B, SIZE>>) -> Option<Self>;

    /// The block that it is, of `pool`, whose brand it has: a brand has one pool.
    fn into_block(self, pool: &mut Pool<'m, B, SIZE>) -> Block<'m, B, SIZE>;
}

impl<'m, B, const SIZE: usize> PlaceOfBlocks<'m, B, SIZE> for Away<'m, B, SIZE> {
    fn of(next: impl FnOnce() -> Option<Self>) -> Option<Self> {
        next()
    }

    fn into_block(self, pool: &mut Pool<'m, B, SIZE>) -> Block<'m, B, SIZE> {
        pool.back(self)
    }
}

impl<'m, B, const SIZE: usize> PlaceOfBlocks<'m, B, SIZE> for NoPlace {
    fn of(_: impl FnOnce() -> Option<Away<'m, B, SIZE>>) -> Option<Self> {
        None
    }

    fn into_block(self, _: &mut Pool<'m, B, SIZE>) -> Block<'m, B, SIZE> {
        match self {}
    }
}

/// The right to give a port blocks of `SIZE` to copy packets into: each holds a whole one of the
/// interface's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyPlaces<const SIZE: usize>(());

impl<const SIZE: usize> CopyPlaces<SIZE> {
    /// For packets of `mtu`, or `None` if one is longer than a block.
    #[must_use]
    pub const fn new(mtu: Mtu) -> Option<Self> {
        if mtu.octets() as usize > SIZE {
            None
        } else {
            Some(Self(()))
        }
    }
}

/// More octets than a block holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockTooShort;

/// How many groups a pool keeps, the shared one and the streams' included.
pub const GROUPS: usize = 8;

/// A pool's group: what its blocks count toward, whichever socket or task holds
/// them. A block counts toward the group it was taken for from then until the
/// pool has it back, so moving it, or dropping whoever handed it over, changes
/// nothing. A limit bounds the group and pins no block: what it does not use
/// stays shared. The streams' group alone may have blocks of its own
/// ([`NewPool::keeping`]), which no other group takes while it has not taken them.
#[derive(Debug)]
pub struct Group<B> {
    index: Index<GROUPS>,
    brand: Tag<B>,
}

impl<B> Group<B> {
    /// The group every pool has, with no limit.
    #[must_use]
    pub const fn shared() -> Self {
        Self {
            index: SHARED,
            brand: PhantomData,
        }
    }

    /// The group every pool has for its TCP connections, with no limit: what
    /// they received, and what is lent to write in for them.
    #[must_use]
    pub const fn streams() -> Self {
        Self {
            index: STREAMS,
            brand: PhantomData,
        }
    }
}

impl<B> Clone for Group<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B> Copy for Group<B> {}

impl<B> PartialEq for Group<B> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<B> Eq for Group<B> {}

// The composition's come before these two, from the first on.
/// The group every pool has for whoever names none.
const SHARED: Index<GROUPS> = Index::constant::<{ GROUPS - 2 }>();
/// The group every pool has for its connections.
const STREAMS: Index<GROUPS> = Index::constant::<{ GROUPS - 1 }>();

/// Why the pool gave no block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockRefused {
    /// None is free, or what is free is kept for the streams' group: until one
    /// comes back.
    NoneFree,
    /// The group is at its limit: until one of its own comes back.
    GroupLimit,
}

#[derive(Clone, Copy, Debug)]
struct Account {
    limit: usize,
    held: usize,
}

/// The free blocks of brand `B`'s storage, chained through their own places,
/// so one that comes back always has its place. The last to come back is the
/// next taken; the first taken of all is the storage's last.
#[derive(Debug)]
pub struct Pool<'m, B, const SIZE: usize> {
    free: Free<'m, SIZE>,
    /// How many blocks its storage has. The number ends here: a pool is of one type whatever it is.
    blocks: usize,
    home: &'m Homeward<'m, SIZE>,
    /// By group: the composition's, the shared one and the streams'. One that has no name has no
    /// block.
    groups: [Account; GROUPS],
    /// Blocks of the streams' group's own.
    streams: usize,
    /// Blocks out that the port has.
    at_port: usize,
    /// What receive loans hold of the driver's buffers. It stays here because
    /// loans outlive a core, as a pool does.
    loans: Loans<'m, B>,
}

impl<'m, B, const SIZE: usize> Pool<'m, B, SIZE> {
    fn new<const BLOCKS: usize>(storage: &'m mut BlockStorage<'m, SIZE, BLOCKS>) -> Self {
        const { Placed::<SIZE>::AS_IN_A_FRAME };
        let BlockStorage { home, places } = storage;
        let home = &*home.write(Homeward::new());
        let mut free = Free::NONE;
        for place in places {
            free.push(place.write(Placed {
                link: Link::Off,
                length: Length::ZERO,
                group: SHARED,
                to: SentTo::Us,
                begins: 0,
                bytes: [0; SIZE],
            }));
        }
        let mut groups = [Account { limit: 0, held: 0 }; GROUPS];
        for bound in [SHARED, STREAMS] {
            bound.slot(&mut groups).limit = usize::MAX;
        }
        Self {
            free,
            blocks: BLOCKS,
            home,
            groups,
            streams: 0,
            at_port: 0,
            loans: Loans::new(&home.loans),
        }
    }

    /// The one account of this network's receive loans. A socket is numbered
    /// here below [`GROUPS`].
    pub const fn loans(&mut self) -> &mut Loans<'m, B> {
        &mut self.loans
    }

    /// As [`NewPool::keeping`] of a pool that has all its blocks.
    #[cfg(test)]
    pub(crate) fn keep(&mut self, blocks: usize) {
        assert!(self.held(Group::streams()) == 0 && self.free() >= blocks);
        self.streams = blocks;
    }

    /// Of the kept blocks, those not taken yet.
    fn untaken(&self) -> usize {
        self.streams.saturating_sub(self.held(Group::streams()))
    }

    fn account(&self, group: Group<B>) -> &Account {
        group.index.entry(&self.groups)
    }

    /// A free block, emptied, for the shared group.
    ///
    /// # Errors
    /// [`BlockRefused`].
    pub fn take(&mut self) -> Result<Block<'m, B, SIZE>, BlockRefused> {
        self.take_as(Group::shared())
    }

    /// A free block, emptied, counted toward `group`.
    ///
    /// # Errors
    /// [`BlockRefused`]: nothing changed.
    pub fn take_as(&mut self, group: Group<B>) -> Result<Block<'m, B, SIZE>, BlockRefused> {
        let place = self.placed(group)?;
        Ok(Block {
            place: Some(place),
            home: self.home,
            brand: PhantomData,
        })
    }

    /// The place of a free block, emptied, counted toward `group`.
    fn placed(&mut self, group: Group<B>) -> Result<&'m mut Placed<'m, SIZE>, BlockRefused> {
        if self.free_for(group) == 0 {
            // What was let go since the last look may be one for it.
            self.take_home();
            if self.free_for(group) == 0 {
                // Some are free for it, so its own limit is what it met.
                return Err(if self.free_as(group) != 0 {
                    BlockRefused::GroupLimit
                } else {
                    BlockRefused::NoneFree
                });
            }
        }
        let place = self.free.pop().ok_or(BlockRefused::NoneFree)?;
        place.holds(Span::of(group.index));
        let account = group.index.slot(&mut self.groups);
        account.held = account.held.saturating_add(1);
        Ok(place)
    }

    /// A free block's place, counted toward `group`, for the port to copy a received packet into: it is the
    /// port's until [`Self::back`].
    ///
    /// # Errors
    /// [`BlockRefused`]: nothing changed.
    pub(crate) fn away(&mut self, group: Group<B>) -> Result<Away<'m, B, SIZE>, BlockRefused> {
        let place = self.placed(group)?;
        self.at_port = self.at_port.saturating_add(1);
        Ok(Away {
            place,
            brand: PhantomData,
        })
    }

    /// The port gave it back: a block again.
    fn back(&mut self, Away { place, brand }: Away<'m, B, SIZE>) -> Block<'m, B, SIZE> {
        self.at_port = self.at_port.saturating_sub(1);
        Block {
            place: Some(place),
            home: self.home,
            brand,
        }
    }

    /// `block` counts toward `group` from here on.
    ///
    /// # Errors
    /// The group is at its limit: `block` counts as it did.
    pub(crate) fn regroup(
        &mut self,
        block: &mut Block<'m, B, SIZE>,
        group: Group<B>,
    ) -> Result<(), BlockRefused> {
        let (span, _) = block.view();
        if span.group == group.index {
            return Ok(());
        }
        if self.below_limit(group) == 0 {
            return Err(BlockRefused::GroupLimit);
        }
        let account = span.group.slot(&mut self.groups);
        account.held = account.held.saturating_sub(1);
        let account = group.index.slot(&mut self.groups);
        account.held = account.held.saturating_add(1);
        block.holds(Span {
            group: group.index,
            ..span
        });
        Ok(())
    }

    /// Let `block` go, and take home what was: it stops counting toward its group now.
    pub fn give(&mut self, block: Block<'m, B, SIZE>) {
        drop(block);
        self.take_home();
    }

    /// Take the blocks that were let go since the last look: only now does each stop counting
    /// toward its group.
    /// How many they were.
    pub fn take_home(&mut self) -> usize {
        self.home.loans.bell().take();
        let mut blocks = 0_usize;
        let mut came = self.home.came.replace(Chain::End);
        while let Some(place) = came.pop() {
            let account = place.group.slot(&mut self.groups);
            account.held = account.held.saturating_sub(1);
            self.free.push(place);
            blocks = blocks.saturating_add(1);
        }
        blocks
    }

    /// The bell that a block or a loan rings as it is let go, since the last look: who waits for
    /// one polls it.
    pub const fn homecoming(&self) -> &'m Bell {
        self.home.loans.bell()
    }

    /// How many blocks `group` may take now.
    // Asked at several places of a turn: one body, not one in each.
    #[inline(never)]
    pub fn free_for(&self, group: Group<B>) -> usize {
        self.free_as(group).min(self.below_limit(group))
    }

    /// The free blocks, less those kept for the streams' group if `group` is
    /// another.
    fn free_as(&self, group: Group<B>) -> usize {
        if group == Group::streams() {
            self.free()
        } else {
            self.free().saturating_sub(self.untaken())
        }
    }

    /// How many blocks `group` is below its limit, free or not.
    pub fn below_limit(&self, group: Group<B>) -> usize {
        let account = self.account(group);
        account.limit.saturating_sub(account.held)
    }

    /// The group holding the most blocks, wherever they are, with their count:
    /// of those with none of their own, since what a group keeps for itself
    /// is no pressure on the others. Of two that hold as many, one with a name.
    pub fn heaviest(&self) -> Option<(Group<B>, usize)> {
        let (index, held) = Index::every()
            .zip(self.groups.iter().map(|account| account.held))
            .rev()
            .filter(|(index, _)| self.streams == 0 || *index != STREAMS)
            .max_by_key(|(_, held)| *held)?;
        let group = Group {
            index,
            brand: PhantomData,
        };
        (held != 0).then_some((group, held))
    }

    /// Blocks out of the pool that count toward `group`.
    pub fn held(&self, group: Group<B>) -> usize {
        self.account(group).held
    }

    /// How many blocks are free.
    pub const fn free(&self) -> usize {
        self.free.count()
    }

    /// How many blocks are out: behind an end, what applications still have,
    /// which comes home whenever they let it go.
    pub const fn outstanding(&self) -> usize {
        self.blocks.saturating_sub(self.free())
    }

    /// Of the blocks that are out, those that the port has to copy into: nobody's to let go.
    pub const fn at_port(&self) -> usize {
        self.at_port
    }
}
