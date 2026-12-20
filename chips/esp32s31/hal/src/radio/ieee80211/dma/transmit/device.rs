//! TRIAL (tasks/701, the third trial, not for merge): a transmit chain as
//! linked buffers, as the hardware follows it.
//!
//! Each buffer of the transmit arena has its own descriptor, at the
//! buffer's index, in a table beside the arena whose length is the arena's
//! count ([`tx_descriptors!`](crate::tx_descriptors!) declares it from the
//! brand). Beside each descriptor the CPU keeps the buffer's link
//! ([`TxLinks`]): `End`, or the next buffer of its chain. A chain is named
//! by its first buffer alone; its length is what its links make it.
//!
//! A queue's device ([`TxQueueDevice`]), one type for every queue, holds
//! two independent facts: its air (free, a chain on the air, that chain
//! ended with its completion) and its next chain (none, or one prepared).
//! [`TxQueueDevice::now`] lends a view of each, apart: a reference to its
//! fact and the chain's name, two words. The descriptors and the links are
//! lent to each transition by their one owner, whatever the queue.
//!
//! What only this module holds, not a type: a buffer lies on at most one
//! chain, of one device's air or next; from a chain's first buffer the
//! links reach `End` within the arena's count, without a cycle; the link
//! of a buffer on no chain is `End`; and each descriptor's link word names
//! the buffer its CPU link names. Every transition writes a chain's links
//! and its descriptors together, and the fact that names the chain.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, BufferIndex, Handle, Span};
use oer_portable_settle::SettleCounter;

use super::{
    AbortIs, ChainEnded, Laid, TxHoldRefused, TxMpdu, TxTableRefused, abort_queue,
    detach_after_completion, lay,
};
use crate::layouts::{DmaRef, DmaWindow, WifiTxDmaDescriptor};
use crate::radio::ieee80211::dma::descriptor::TxDescriptor;
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacPlacement, MacTxAbortCause, MacTxCompletionObservation, MacTxDetachStuck, MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use crate::radio::ieee80211::tx_queue::{TxIdle, TxQueue, TxReset};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

/// The descriptors of a transmit arena, one a buffer, at its index.
/// Placed by [`tx_descriptors!`](crate::tx_descriptors!).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxBufferDescriptors<const N: usize> {
    at: [TxDescriptor; N],
}

/// The key of the descriptor table of the arena [`Self::Brand`], `N` its
/// count: a type with one table.
///
/// # Safety
///
/// [`TxDescriptorsKey::claim`] gives a placement of a static that no other
/// key names, at most once over the image's run. Only
/// [`tx_descriptors!`](crate::tx_descriptors!) implements this trait.
#[expect(
    unsafe_code,
    reason = "a transmit arena's descriptor key names its one table"
)]
pub unsafe trait TxDescriptorsKey<const N: usize>: Sized + 'static {
    /// The arena whose buffers the descriptors are.
    type Brand: Brand<Window = DmaWindow>;
    /// The key's table, the first time; `None` once claimed.
    #[doc(hidden)]
    fn claim() -> Option<Placed<TxBufferDescriptors<N>>>;
}

/// Declare the descriptor table of the transmit arena `brand`, one a
/// buffer, its length the brand's count, placed in the DMA memory of
/// `block`:
///
/// ```ignore
/// oer_chips_esp32s31_hal::tx_descriptors! {
///     pub(crate) Sent: for Frames, in block "transmit_descriptors";
/// }
/// ```
#[macro_export]
macro_rules! tx_descriptors {
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident: for $brand:ty, in block $block:literal;
    ) => {
        $(#[$meta])*
        $vis enum $name {}

        const _: () = {
            $crate::dma_static! {
                static PLACE: $crate::radio::ieee80211::dma::transmit::device::TxBufferDescriptors<
                    { <$brand as ::oer_portable_memory::arena::Brand>::COUNT },
                > = zeroed in block $block;
            }

            // SAFETY: `PLACE` is a static of this anonymous constant, which
            // nothing outside it names, and its `take` gives its value at
            // most once. The impl is this macro's, audited in the HAL's
            // home.
            unsafe impl
                $crate::radio::ieee80211::dma::transmit::device::TxDescriptorsKey<
                    { <$brand as ::oer_portable_memory::arena::Brand>::COUNT },
                > for $name
            {
                type Brand = $brand;

                fn claim() -> ::core::option::Option<
                    $crate::system::memory::dma_static::Placed<
                        $crate::radio::ieee80211::dma::transmit::device::TxBufferDescriptors<
                            { <$brand as ::oer_portable_memory::arena::Brand>::COUNT },
                        >,
                    >,
                > {
                    PLACE.take()
                }
            }
        };
    };
}

/// A buffer's link on the CPU's side: the next buffer of its chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link<const N: usize> {
    /// The chain's last buffer, or a buffer on no chain.
    End,
    /// The next buffer.
    Next(Index<N>),
}

/// The descriptors of the arena of `K` and their links: one owner for
/// every queue, lent to each transition.
pub struct TxLinks<K, const N: usize> {
    descriptors: &'static TxBufferDescriptors<N>,
    /// Each descriptor's address, as the MAC follows a link: constants,
    /// made once at the claim from the table's projection, not a state.
    addresses: [DmaRef<WifiTxDmaDescriptor>; N],
    next: [Link<N>; N],
    _key: PhantomData<fn() -> K>,
}

impl<K: TxDescriptorsKey<N>, const N: usize> TxLinks<K, N> {
    /// The key's table, projected in the space `S`, built in `place`:
    /// every descriptor zero, every link `End`.
    ///
    /// # Errors
    ///
    /// [`TxTableRefused`]: the table was claimed before, or it has no DMA
    /// address in `S` (nothing was written).
    pub fn claim<S: DmaSpace>(
        place: &mut MaybeUninit<Self>,
    ) -> Result<Occupied<'_, Self>, TxTableRefused> {
        const {
            if N != <K::Brand as Brand>::COUNT {
                panic!("an arena's descriptors are one a buffer")
            }
        }
        let table = K::claim().ok_or(TxTableRefused::Claimed)?;
        let projected = PlacementProjection::try_with::<S, _, _>(table, |table, projection| {
            let first = projection.table(table.at.iter().map(TxDescriptor::layout))?;
            let mut addresses = [first.first(); N];
            for (address, descriptor) in addresses.iter_mut().zip(&table.at) {
                *address = projection.link(descriptor.layout())?;
            }
            Ok(addresses)
        });
        let (descriptors, addresses) = projected.map_err(|_| TxTableRefused::Unplaced)?;
        for descriptor in &descriptors.at {
            descriptor.clear();
        }
        Ok(Occupied::fill(
            place,
            Self {
                descriptors,
                addresses,
                next: [Link::End; N],
                _key: PhantomData,
            },
        ))
    }
}

impl<K, const N: usize> TxLinks<K, N> {
    /// Link `from` to `to` on both sides: the CPU's link and the
    /// descriptor's link word.
    fn link(&mut self, from: Index<N>, to: Link<N>) {
        *from.slot(&mut self.next) = to;
        let next = match to {
            Link::End => None,
            Link::Next(to) => Some(*to.entry(&self.addresses)),
        };
        from.entry(&self.descriptors.at).relink(next);
    }
}

/// A frame laid out in its buffer, the CPU's: what a chain takes.
pub struct TxLaid<B: Brand, const SIZE: usize>(Laid<B, SIZE>);

impl<B: Brand, const SIZE: usize> TxLaid<B, SIZE> {
    /// The buffer's handle back, the frame unsent.
    pub fn into_handle(self) -> Handle<B> {
        let Self(Laid { handle, .. }) = self;
        handle
    }
}

/// Lay the frame `mpdu` out in `handle`'s buffer of `arena`.
///
/// # Errors
///
/// [`TxHoldRefused`] with the handle, its bytes unwritten: the frame's
/// geometry does not fit the buffer (the network's input).
pub fn lay_out<B: Brand<Window = DmaWindow>, const SIZE: usize, const BYTES: usize>(
    arena: &Arena<B, BYTES>,
    handle: Handle<B>,
    mpdu: TxMpdu,
    entry: TxEntry,
    capacity: TxCapacity,
) -> Result<TxLaid<B, SIZE>, (TxHoldRefused, Handle<B>)> {
    lay(arena, handle, mpdu, entry, capacity).map(TxLaid)
}

/// A chain, named by its first buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Chain<const N: usize> {
    first: Index<N>,
}

/// A frame's place in its chain, the first at zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPosition<const N: usize>(Index<N>);

impl<const N: usize> TxPosition<N> {
    /// The position, the first at zero.
    pub const fn get(self) -> usize {
        self.0.get()
    }

    /// The position under a bound `WIDER` at least the arena's count.
    pub const fn widen<const WIDER: usize>(self) -> Index<WIDER> {
        self.0.widen()
    }
}

/// What a settlement does with a frame of the ended chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxFrameEnd {
    /// Its buffer comes back.
    Released,
    /// It stays lent and linked, first of the next chain, in its order.
    Kept,
}

/// The queue's air.
enum Air<const N: usize> {
    Free,
    Sending(Chain<N>),
    Ended(Chain<N>, MacTxCompletionObservation),
}

/// The queue's next chain.
enum Next<const N: usize> {
    Empty,
    Ready(Chain<N>),
}

/// Queue `Q` over the arena of the descriptors `K`, `N` buffers.
pub struct TxQueueDevice<Q: TxQueue, K, const N: usize> {
    air: Air<N>,
    next: Next<N>,
    _queue: PhantomData<fn() -> (Q, K)>,
}

/// The device's air now: one view a state.
pub enum TxAirNow<'d, Q: TxQueue, K, const N: usize> {
    /// No chain on the air.
    Free(TxFree<'d, Q, K, N>),
    /// A chain on the air.
    OnAir(TxOnAir<'d, Q, K, N>),
    /// The chain ended, with its completion.
    Ended(TxEnded<'d, Q, K, N>, MacTxCompletionObservation),
}

/// The device's next chain now.
pub enum TxNextNow<'d, Q: TxQueue, K, const N: usize> {
    /// None prepared.
    Empty(TxNextEmpty<'d, Q, K, N>),
    /// One prepared.
    Ready(TxNextReady<'d, Q, K, N>),
}

/// The free air's view.
pub struct TxFree<'d, Q: TxQueue, K, const N: usize> {
    air: &'d mut Air<N>,
    _queue: PhantomData<fn() -> (Q, K)>,
}

/// The view of a chain on the air: the air and the chain's name.
pub struct TxOnAir<'d, Q: TxQueue, K, const N: usize> {
    air: &'d mut Air<N>,
    chain: Chain<N>,
    _queue: PhantomData<fn() -> (Q, K)>,
}

/// The view of the ended chain: the air and the chain's name.
pub struct TxEnded<'d, Q: TxQueue, K, const N: usize> {
    air: &'d mut Air<N>,
    chain: Chain<N>,
    _queue: PhantomData<fn() -> (Q, K)>,
}

/// The view of no next chain.
pub struct TxNextEmpty<'d, Q: TxQueue, K, const N: usize> {
    next: &'d mut Next<N>,
    _queue: PhantomData<fn() -> (Q, K)>,
}

/// The view of the prepared next chain: the fact and the chain's name.
pub struct TxNextReady<'d, Q: TxQueue, K, const N: usize> {
    next: &'d mut Next<N>,
    chain: Chain<N>,
    _queue: PhantomData<fn() -> (Q, K)>,
}

/// What the abort of the chain on the air gave.
pub enum TxAborted<'d, Q: TxQueue, K, const N: usize> {
    /// VALID was set: the queue disabled, every frame back, the air free.
    Released(TxFree<'d, Q, K, N>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir(TxOnAir<'d, Q, K, N>),
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge(TxOnAir<'d, Q, K, N>),
}

/// A settlement's result: the free air and the next chain, with the kept
/// frames first; or, when the detach found the queue still holding its
/// chain, which the hardware must not do, the observation for the
/// caller's indication, nothing given back, and the views as they were.
pub type TxSettled<'d, 'n, Q, K, const N: usize> = Result<
    (TxFree<'d, Q, K, N>, TxNextNow<'n, Q, K, N>),
    (
        MacTxDetachStuck,
        TxEnded<'d, Q, K, N>,
        TxNextNow<'n, Q, K, N>,
    ),
>;

impl<Q: TxQueue, K, const N: usize> TxQueueDevice<Q, K, N> {
    /// The device, built in its place from the queue's idle right of the
    /// MAC's opening, which ends here: the air free, no next chain.
    pub fn build(place: &mut MaybeUninit<Self>, queue: TxIdle<Q>) -> Occupied<'_, Self> {
        let TxIdle { .. } = queue;
        Occupied::fill(
            place,
            Self {
                air: Air::Free,
                next: Next::Empty,
                _queue: PhantomData,
            },
        )
    }

    /// The air and the next chain now: each the view of its one state,
    /// apart.
    pub fn now(&mut self) -> (TxAirNow<'_, Q, K, N>, TxNextNow<'_, Q, K, N>) {
        let Self { air, next, .. } = self;
        let air = match *air {
            Air::Free => TxAirNow::Free(TxFree {
                air,
                _queue: PhantomData,
            }),
            Air::Sending(chain) => TxAirNow::OnAir(TxOnAir {
                air,
                chain,
                _queue: PhantomData,
            }),
            Air::Ended(chain, completion) => TxAirNow::Ended(
                TxEnded {
                    air,
                    chain,
                    _queue: PhantomData,
                },
                completion,
            ),
        };
        let next = match *next {
            Next::Empty => TxNextNow::Empty(TxNextEmpty {
                next,
                _queue: PhantomData,
            }),
            Next::Ready(chain) => TxNextNow::Ready(TxNextReady {
                next,
                chain,
                _queue: PhantomData,
            }),
        };
        (air, next)
    }
}

impl<Q: TxQueue, K: TxDescriptorsKey<N>, const N: usize> TxQueueDevice<Q, K, N> {
    /// The device's stop by the reset's part of its queue: the chain on the
    /// air or ended, then the next chain, back to `each`, each frame with
    /// its position in its chain; the place, empty.
    pub fn stop<'p, const BYTES: usize>(
        device: Occupied<'p, Self>,
        links: &mut TxLinks<K, N>,
        arena: &Arena<K::Brand, BYTES>,
        reset: TxReset<Q>,
        mut each: impl FnMut(Handle<K::Brand>, TxPosition<N>),
    ) -> &'p mut MaybeUninit<Self> {
        let (device, place) = Occupied::vacate(device);
        let Self { air, next, .. } = device;
        // The reset ended every queue's chain; a next chain's buffers were
        // not published since their last end.
        let ended = ChainEnded::queue_reset(arena, reset);
        if let Air::Sending(chain) | Air::Ended(chain, _) = air {
            release(links, &ended, chain, &mut each);
        }
        if let Next::Ready(chain) = next {
            release(links, &ended, chain, &mut each);
        }
        place
    }
}

/// Every buffer of `chain`, in its order, back to `each` with its
/// position; its link `End`. The walk takes at most the arena's count of
/// steps: a chain's links reach `End` within it.
fn release<K, B: Brand, const N: usize, const BYTES: usize>(
    links: &mut TxLinks<K, N>,
    ended: &ChainEnded<'_, B, BYTES>,
    chain: Chain<N>,
    mut each: impl FnMut(Handle<B>, TxPosition<N>),
) {
    let mut at = Link::Next(chain.first);
    for position in Index::<N>::every() {
        let Link::Next(buffer) = at else { break };
        at = *buffer.entry(&links.next);
        links.link(buffer, Link::End);
        each(
            ended.reclaim(BufferIndex::of(buffer), Span::FULL),
            TxPosition(position),
        );
    }
}

impl<'d, Q: TxQueue, K: TxDescriptorsKey<N>, const N: usize> TxNextEmpty<'d, Q, K, N> {
    /// Prepare the next chain: `first` and every frame of `rest`, each lent
    /// from its entry, its descriptor written and linked to the next, the
    /// last link `End`. Nothing is published.
    pub fn prepare<const SIZE: usize, const BYTES: usize>(
        self,
        links: &mut TxLinks<K, N>,
        arena: &Arena<K::Brand, BYTES>,
        first: TxLaid<K::Brand, SIZE>,
        rest: impl Iterator<Item = TxLaid<K::Brand, SIZE>>,
    ) -> TxNextReady<'d, Q, K, N> {
        let lend = |links: &mut TxLinks<K, N>, TxLaid(laid): TxLaid<K::Brand, SIZE>| {
            let Laid {
                handle,
                first,
                word,
            } = laid;
            let (index, address) = arena.lend_at(handle, first);
            let at = index.index::<N>();
            at.entry(&links.descriptors.at)
                .publish_owned(word, address, None);
            at
        };
        let head = lend(links, first);
        let mut last = head;
        for frame in rest {
            let at = lend(links, frame);
            links.link(last, Link::Next(at));
            last = at;
        }
        let chain = Chain { first: head };
        *self.next = Next::Ready(chain);
        TxNextReady {
            next: self.next,
            chain,
            _queue: PhantomData,
        }
    }
}

/// How many of the prepared chain's first frames one publication sends:
/// the frames through a position (one for a single, a prefix for an
/// aggregate). A prefix longer than the chain is the whole chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPrefix<const N: usize>(Index<N>);

impl<const N: usize> TxPrefix<N> {
    /// The first frame alone: a single.
    pub const SINGLE: Self = Self(Index::constant::<0>());

    /// The frames through position `last`.
    pub const fn through(last: Index<N>) -> Self {
        Self(last)
    }
}

impl<'d, Q: TxQueue, K, const N: usize> TxFree<'d, Q, K, N> {
    /// Put the prefix `prefix` of the prepared chain on the air with
    /// `program` as one PPDU: the chain cut after the prefix (its last link
    /// `End` on both sides, before the start), the queue published at its
    /// first descriptor. The rest stays prepared, from position zero.
    pub fn send<'n, M: MacPlacement>(
        self,
        next: TxNextReady<'n, Q, K, N>,
        prefix: TxPrefix<N>,
        mac: &mut WifiMacHal<'_, M>,
        links: &mut TxLinks<K, N>,
        program: MacTxProgram,
    ) -> (TxOnAir<'d, Q, K, N>, TxNextNow<'n, Q, K, N>) {
        let TxNextReady { next, chain, .. } = next;
        let TxPrefix(last) = prefix;
        let mut at = chain.first;
        for _ in 0..last.get() {
            let Link::Next(following) = *at.entry(&links.next) else {
                break;
            };
            at = following;
        }
        let rest = *at.entry(&links.next);
        links.link(at, Link::End);
        mac.registers()
            .start_chain_mac_tx(Q::INDEX, *chain.first.entry(&links.addresses), program);
        *self.air = Air::Sending(chain);
        let rest = match rest {
            Link::End => {
                *next = Next::Empty;
                TxNextNow::Empty(TxNextEmpty {
                    next,
                    _queue: PhantomData,
                })
            }
            Link::Next(first) => {
                let chain = Chain { first };
                *next = Next::Ready(chain);
                TxNextNow::Ready(TxNextReady {
                    next,
                    chain,
                    _queue: PhantomData,
                })
            }
        };
        (
            TxOnAir {
                air: self.air,
                chain,
                _queue: PhantomData,
            },
            rest,
        )
    }
}

impl<'d, Q: TxQueue, K: TxDescriptorsKey<N>, const N: usize> TxOnAir<'d, Q, K, N> {
    /// The chain's end, if the MAC reports it: the queue's completion
    /// taken and acknowledged.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    pub fn ended<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> Result<(TxEnded<'d, Q, K, N>, MacTxCompletionObservation), Self> {
        let Some(observation) = mac.registers().take_mac_tx_completion(Q::INDEX) else {
            return Err(self);
        };
        *self.air = Air::Ended(self.chain, observation);
        Ok((
            TxEnded {
                air: self.air,
                chain: self.chain,
                _queue: PhantomData,
            },
            observation,
        ))
    }

    /// The vendor's abort of the queue for `cause`: when it found VALID set,
    /// every frame back to `each` with its position, the air free.
    pub fn abort<M, C, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        links: &mut TxLinks<K, N>,
        arena: &Arena<K::Brand, BYTES>,
        cause: MacTxAbortCause,
        counter: &C,
        each: impl FnMut(Handle<K::Brand>, TxPosition<N>),
    ) -> TxAborted<'d, Q, K, N>
    where
        M: MacPlacement,
        C: SettleCounter + ?Sized,
    {
        match abort_queue::<Q, M, C>(mac, cause, counter) {
            AbortIs::Released(aborted) => {
                release(
                    links,
                    &ChainEnded::aborted(arena, aborted),
                    self.chain,
                    each,
                );
                *self.air = Air::Free;
                TxAborted::Released(TxFree {
                    air: self.air,
                    _queue: PhantomData,
                })
            }
            AbortIs::OnAir => TxAborted::OnAir(self),
            AbortIs::NoEdge => TxAborted::NoEdge(self),
        }
    }
}

/// What a settlement does with each frame of the ended chain: `decide`
/// answers for its position; a kept frame is lent to `rewrite`, a released
/// one given to `each`.
pub struct TxSettlement<D, R, E> {
    decide: D,
    rewrite: R,
    each: E,
}

impl<D, R, E> TxSettlement<D, R, E> {
    /// The three answers of a settlement over `B`'s buffers.
    pub fn new<B: Brand, const N: usize>(decide: D, rewrite: R, each: E) -> Self
    where
        D: FnMut(TxPosition<N>) -> TxFrameEnd,
        R: FnMut(&mut Handle<B>, TxPosition<N>),
        E: FnMut(Handle<B>, TxPosition<N>),
    {
        Self {
            decide,
            rewrite,
            each,
        }
    }
}

/// The frames a settlement keeps, linked as it walks: none yet, or the
/// first and the last.
enum Kept<const N: usize> {
    None,
    Chain { first: Index<N>, last: Index<N> },
}

impl<'d, Q: TxQueue, K: TxDescriptorsKey<N>, const N: usize> TxEnded<'d, Q, K, N> {
    /// Detach the queue, then walk the chain once, in its order: each frame
    /// `decide` releases back to `each` with its position; each it keeps is
    /// reclaimed under the detach's proof, lent to `rewrite` by `&mut` for
    /// its header (a Retry bit), and lent again at once, its descriptor
    /// owned by the hardware again, linked in its order, first of the next
    /// chain (before a prepared one). The air free.
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`] with the views: ENABLE or VALID still set after
    /// the detach, which the hardware must not do; nothing given back, the
    /// air still ended (a later settlement detaches again), for the
    /// caller's indication; the stop's reset gives the chain back.
    pub fn settle<'n, M: MacPlacement, D, R, E, const BYTES: usize>(
        self,
        next: TxNextNow<'n, Q, K, N>,
        mac: &mut WifiMacHal<'_, M>,
        links: &mut TxLinks<K, N>,
        arena: &Arena<K::Brand, BYTES>,
        settlement: TxSettlement<D, R, E>,
    ) -> TxSettled<'d, 'n, Q, K, N>
    where
        D: FnMut(TxPosition<N>) -> TxFrameEnd,
        R: FnMut(&mut Handle<K::Brand>, TxPosition<N>),
        E: FnMut(Handle<K::Brand>, TxPosition<N>),
    {
        let TxSettlement {
            mut decide,
            mut rewrite,
            mut each,
        } = settlement;
        let detached = match detach_after_completion::<Q, M>(mac) {
            Ok(detached) => detached,
            Err(stuck) => return Err((stuck, self, next)),
        };
        let ended = ChainEnded::detached(arena, detached);
        let mut kept = Kept::None;
        let mut at = Link::Next(self.chain.first);
        for position in Index::<N>::every() {
            let Link::Next(buffer) = at else { break };
            at = *buffer.entry(&links.next);
            let position = TxPosition(position);
            match decide(position) {
                TxFrameEnd::Released => {
                    links.link(buffer, Link::End);
                    each(ended.reclaim(BufferIndex::of(buffer), Span::FULL), position);
                }
                TxFrameEnd::Kept => {
                    let mut handle = ended.reclaim(BufferIndex::of(buffer), Span::FULL);
                    rewrite(&mut handle, position);
                    // The same buffer lent again: its descriptor's buffer
                    // word stays as published, so the address is not
                    // written; the hardware owns the descriptor again.
                    let (_index, _address) = arena.lend(handle);
                    buffer.entry(&links.descriptors.at).reown();
                    kept = match kept {
                        Kept::None => Kept::Chain {
                            first: buffer,
                            last: buffer,
                        },
                        Kept::Chain { first, last } => {
                            links.link(last, Link::Next(buffer));
                            Kept::Chain {
                                first,
                                last: buffer,
                            }
                        }
                    };
                }
            }
        }
        *self.air = Air::Free;
        let free = TxFree {
            air: self.air,
            _queue: PhantomData,
        };
        let Kept::Chain { first, last } = kept else {
            return Ok((free, next));
        };
        let (fact, tail) = match next {
            TxNextNow::Empty(TxNextEmpty { next, .. }) => (next, Link::End),
            TxNextNow::Ready(TxNextReady { next, chain, .. }) => (next, Link::Next(chain.first)),
        };
        links.link(last, tail);
        let chain = Chain { first };
        *fact = Next::Ready(chain);
        Ok((
            free,
            TxNextNow::Ready(TxNextReady {
                next: fact,
                chain,
                _queue: PhantomData,
            }),
        ))
    }
}

#[cfg(test)]
impl<K, const N: usize> TxLinks<K, N> {
    /// The descriptors' buffer and link words, by buffer: what the MAC
    /// follows.
    pub(super) fn words(&self) -> [(u32, u32); N] {
        let mut words = [(0, 0); N];
        for (word, descriptor) in words.iter_mut().zip(&self.descriptors.at) {
            *word = (descriptor.buffer_address(), descriptor.next_address());
        }
        words
    }

    /// The descriptor address of buffer `buffer`.
    pub(super) fn address(&self, buffer: usize) -> Option<DmaRef<WifiTxDmaDescriptor>> {
        self.addresses.get(buffer).copied()
    }
}
