//! A transmit queue of the MAC with its own table of descriptors: one
//! device over the arena ([`TxQueueDevice`]; the steps and their records
//! are in the module's README).
//!
//! The device's state is its own data, written in this module only: the
//! queue free, a chain on the air, or that chain ended, and beside the
//! descriptors one place a descriptor, empty or holding a lent frame's
//! data. No right rests in it between two events: the right to take the
//! buffers back is made by the hardware's observation (the detach, the
//! abort that found VALID set, the reset) and spent on the chain whole in
//! the same call. A view ([`TxQueueDevice::now`]) is the device's
//! reference; its type is the state, so no transition reads it again.
//!
//! What only this module holds, not a type: with the queue free every place
//! is empty, and a chain's frames are the places not empty; every
//! transition writes the state and the places together.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, BufferIndex, Handle, Released, Span};
use oer_portable_settle::SettleCounter;

use crate::layouts::{
    DmaRef, DmaWindow, DmaWindowAddress, WifiTxDmaDescriptor, WifiTxDmaDescriptorControl,
};
use crate::radio::ieee80211::dma::descriptor::{TxDescriptor, tx_owned_word};
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacHtAmpduCompletionObservation, MacPlacement, MacTxAbortCause, MacTxAbortOutcome,
    MacTxCompletionObservation, MacTxDetachStuck, MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{
    TX_ENTRY_BYTES, TxCapacity, TxEntry, TxFrame, TxFrameRefused,
};
use crate::radio::ieee80211::tx_queue::{TxIdle, TxQueue, TxReset};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

#[cfg(test)]
mod tests;

/// The descriptors of a transmit queue's table. Placed by
/// [`tx_table!`](crate::tx_table!).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxDescriptors<const N: usize> {
    chain: [TxDescriptor; N],
}

/// The key of one table of `N` descriptors: a type with one table,
/// declared with it by [`tx_table!`](crate::tx_table!). A device of one key
/// is another type than a device of another.
///
/// # Safety
///
/// [`TxTableKey::claim`] gives a placement of a static that no other key
/// names, at most once over the image's run. Only
/// [`tx_table!`](crate::tx_table!) implements this trait.
#[expect(unsafe_code, reason = "a transmit table's key names its one table")]
pub unsafe trait TxTableKey<const N: usize>: Sized + 'static {
    /// The key's table, the first time; `None` once claimed.
    #[doc(hidden)]
    fn claim() -> Option<Placed<TxDescriptors<N>>>;
}

/// Declare a transmit table's key and its one table of `descriptors`
/// descriptors, placed in the DMA memory of `block`:
///
/// ```ignore
/// oer_chips_esp32s31_hal::tx_table! {
///     pub(crate) Long0: descriptors 8 in block "transmit_long_0";
/// }
/// ```
///
/// Its table is claimed once ([`TxTable::claim`]).
#[macro_export]
macro_rules! tx_table {
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident: descriptors $count:literal in block $block:literal;
    ) => {
        $(#[$meta])*
        $vis enum $name {}

        const _: () = {
            $crate::dma_static! {
                static PLACE: $crate::radio::ieee80211::dma::transmit::TxDescriptors<$count> =
                    zeroed in block $block;
            }

            // SAFETY: `PLACE` is a static of this anonymous constant, which
            // nothing outside it names, and its `take` gives its value at
            // most once. The impl is this macro's, audited in the HAL's
            // home.
            unsafe impl $crate::radio::ieee80211::dma::transmit::TxTableKey<$count> for $name {
                fn claim() -> ::core::option::Option<
                    $crate::system::memory::dma_static::Placed<
                        $crate::radio::ieee80211::dma::transmit::TxDescriptors<$count>,
                    >,
                > {
                    PLACE.take()
                }
            }
        };
    };
}

/// Why a key's table was not given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxTableRefused {
    /// The key's table was claimed before.
    Claimed,
    /// The table had no DMA address in the space.
    Unplaced,
}

/// The key `K`'s descriptor table, claimed once: its descriptors, held
/// exclusively, and their DMA addresses. Out of a device it is at rest: the
/// claim gives it before any device, and a device's stop gives it back
/// after the reset that ended its chain.
pub struct TxTable<K, const N: usize> {
    descriptors: &'static mut TxDescriptors<N>,
    /// Each descriptor's own address.
    links: [DmaRef<WifiTxDmaDescriptor>; N],
    _key: PhantomData<fn() -> K>,
}

impl<K: TxTableKey<N>, const N: usize> TxTable<K, N> {
    /// The key's table, projected in the space `S`: the one of each key,
    /// the first time.
    ///
    /// # Errors
    ///
    /// [`TxTableRefused`]: the table was claimed before, or it has no DMA
    /// address in `S` (nothing was written).
    pub fn claim<S: DmaSpace>() -> Result<Self, TxTableRefused> {
        let table = K::claim().ok_or(TxTableRefused::Claimed)?;
        let projected = PlacementProjection::try_with::<S, _, _>(table, |table, projection| {
            let addresses = projection.table(table.chain.iter().map(TxDescriptor::layout))?;
            let mut links = [addresses.first(); N];
            for (link, descriptor) in links.iter_mut().zip(&table.chain) {
                *link = projection.link(descriptor.layout())?;
            }
            Ok(links)
        });
        match projected {
            Ok((descriptors, links)) => Ok(Self {
                descriptors,
                links,
                _key: PhantomData,
            }),
            Err(_) => Err(TxTableRefused::Unplaced),
        }
    }
}

/// Where a frame lies in its buffer: the MPDU's first byte, counted in the
/// bytes its handle gives, and its length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxMpdu {
    /// The MPDU's first byte in the handle's bytes; the eight-byte entry
    /// lies before it.
    pub at: usize,
    /// The MPDU's bytes, without the MIC and the FCS the MAC appends.
    pub length: usize,
    /// The MIC the MAC appends.
    pub hardware_mic_length: usize,
}

/// Why a frame was not laid out: its handle comes back with it, the
/// buffer's bytes unwritten.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxLayRefused {
    /// The MPDU begins less than the entry's eight bytes into the handle's
    /// bytes.
    NoEntryRoom,
    /// The layout refused the frame.
    Frame(TxFrameRefused),
    /// The descriptor's capacity is wider than its field.
    Capacity,
}

/// A frame laid out in its buffer, the CPU's: what a send takes.
pub struct TxLaid<B: Brand, const SIZE: usize> {
    handle: Handle<B>,
    /// The entry's first byte in the buffer: where the MAC begins to read.
    first: Index<SIZE>,
    /// The descriptor's word 0: its capacity, the transfer, owned and last.
    word: WifiTxDmaDescriptorControl,
}

impl<B: Brand<Window = DmaWindow>, const SIZE: usize> TxLaid<B, SIZE> {
    /// Lay the frame `mpdu` out in `handle`'s buffer of `arena`: the entry
    /// before it, the MIC and FCS room after it zeroed.
    ///
    /// # Errors
    ///
    /// [`TxLayRefused`] with the handle, its bytes unwritten: the frame's
    /// geometry does not fit the buffer (the network's input).
    pub fn lay<const BYTES: usize>(
        arena: &Arena<B, BYTES>,
        mut handle: Handle<B>,
        mpdu: TxMpdu,
        entry: TxEntry,
        capacity: TxCapacity,
    ) -> Result<Self, (TxLayRefused, Handle<B>)> {
        let Some(entry_at) = mpdu.at.checked_sub(TX_ENTRY_BYTES) else {
            return Err((TxLayRefused::NoEntryRoom, handle));
        };
        let start = handle.span().start();
        let laid = match arena.bytes_mut(&mut handle).get_mut(entry_at..) {
            Some(buffer) => TxFrame::lay_out(
                buffer,
                mpdu.length,
                mpdu.hardware_mic_length,
                entry,
                capacity,
            ),
            None => Err(TxFrameRefused::BufferTooSmall),
        };
        let frame = match laid {
            Ok(frame) => frame,
            Err(refused) => return Err((TxLayRefused::Frame(refused), handle)),
        };
        // The frame was laid out from `entry_at`, so that byte is the
        // buffer's: an index past it would have left no room to lay out.
        let Some(first) = start
            .checked_add(entry_at)
            .and_then(|first| Index::<SIZE>::new(first).ok())
        else {
            return Err((TxLayRefused::Frame(TxFrameRefused::BufferTooSmall), handle));
        };
        let Some(word) = tx_owned_word(frame.descriptor_capacity(), frame.transfer_length()) else {
            return Err((TxLayRefused::Capacity, handle));
        };
        Ok(Self {
            handle,
            first,
            word,
        })
    }

    /// The buffer's handle back, the frame unsent.
    pub fn into_handle(self) -> Handle<B> {
        let Self { handle, .. } = self;
        handle
    }
}

/// One descriptor's place of the device: its frame's data while the frame
/// is lent, which gives nothing by itself (a [`BufferIndex`] is data).
enum Place<B: Brand, T> {
    /// No frame: the queue is free, or its chain is shorter than the table.
    Empty,
    /// A lent frame: which buffer, its handle's span, the caller's tag.
    Lent {
        index: BufferIndex<B>,
        span: Span<B>,
        tag: T,
    },
}

impl<B: Brand, T: Copy> Clone for Place<B, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, T: Copy> Copy for Place<B, T> {}

/// How the queue's chain ended: the completion the MAC reported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxCompletion {
    /// The queue's completion.
    Frame(MacTxCompletionObservation),
    /// The queue's completion with the BlockAck the chain solicited.
    BlockAck(MacHtAmpduCompletionObservation),
}

/// The queue's state: what is alive in it, the queue's facts.
#[derive(Clone, Copy)]
enum QueueIs {
    Free,
    OnAir,
    Ended(TxCompletion),
}

/// Queue `Q` with the table of the key `K`, `N` descriptors, over buffers
/// of `B` of `SIZE` bytes; `T` is the caller's tag of a frame.
pub struct TxQueueDevice<Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    table: TxTable<K, N>,
    places: [Place<B, T>; N],
    air: QueueIs,
    _queue: PhantomData<fn() -> Q>,
}

impl<Q, K, B, T, const SIZE: usize, const N: usize> TxQueueDevice<Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    K: TxTableKey<N>,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// The device, built in its place from the queue's idle right of the
    /// MAC's opening, which ends here, and the table: every descriptor
    /// zero, every place empty, the queue free.
    pub fn build(
        place: &mut MaybeUninit<Self>,
        table: TxTable<K, N>,
        queue: TxIdle<Q>,
    ) -> Occupied<'_, Self> {
        let TxIdle { .. } = queue;
        for descriptor in &table.descriptors.chain {
            descriptor.clear();
        }
        Occupied::fill(
            place,
            Self {
                table,
                places: [Place::Empty; N],
                air: QueueIs::Free,
                _queue: PhantomData,
            },
        )
    }

    /// The queue now: the view of its one state, and the chain's
    /// completion when it ended.
    pub fn now(&mut self) -> TxNow<'_, Q, K, B, T, SIZE, N> {
        match self.air {
            QueueIs::Free => TxNow::Free(TxFree { device: self }),
            QueueIs::OnAir => TxNow::OnAir(TxOnAir { device: self }),
            QueueIs::Ended(completion) => TxNow::Ended(TxEnded { device: self }, completion),
        }
    }

    /// The device's stop by the reset's part of its queue: a chain on the
    /// air or ended back to `each` in the chain's order; the table back,
    /// and the place, empty.
    pub fn stop<'p, const BYTES: usize>(
        device: Occupied<'p, Self>,
        arena: &Arena<B, BYTES>,
        reset: TxReset<Q>,
        each: impl FnMut(Handle<B>, T),
    ) -> (TxTable<K, N>, &'p mut MaybeUninit<Self>) {
        let (
            Self {
                table, mut places, ..
            },
            place,
        ) = device.vacate();
        give_back(&mut places, &ChainEnded::queue_reset(arena, reset), each);
        (table, place)
    }
}

/// Every lent frame's buffer back to `each`, with its tag, in the chain's
/// order, its place empty: the end `ended` spent on the chain whole.
fn give_back<B: Brand, T: Copy, const BYTES: usize, const N: usize>(
    places: &mut [Place<B, T>; N],
    ended: &ChainEnded<'_, B, BYTES>,
    mut each: impl FnMut(Handle<B>, T),
) {
    for place in places {
        if let Place::Lent { index, span, tag } = *place {
            *place = Place::Empty;
            each(ended.reclaim(index, span), tag);
        }
    }
}

/// The view of the queue in its one state.
pub enum TxNow<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    /// No chain: a send.
    Free(TxFree<'d, Q, K, B, T, SIZE, N>),
    /// A chain on the air.
    OnAir(TxOnAir<'d, Q, K, B, T, SIZE, N>),
    /// The chain ended: its settlement, and the completion that ended it.
    Ended(TxEnded<'d, Q, K, B, T, SIZE, N>, TxCompletion),
}

/// The free queue's view.
pub struct TxFree<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
}

/// The view of the queue with a chain on the air.
pub struct TxOnAir<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
}

/// The view of the queue whose chain ended.
pub struct TxEnded<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
}

/// What the question of the chain's end gave: the ended queue's view with
/// the completion `O` the MAC reported, or the view on the air back.
pub type TxEnding<'d, Q, K, B, T, const SIZE: usize, const N: usize, O> =
    Result<(TxEnded<'d, Q, K, B, T, SIZE, N>, O), TxOnAir<'d, Q, K, B, T, SIZE, N>>;

/// What the abort of the chain on the air gave.
pub enum TxAborted<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    /// VALID was set: the queue disabled, every frame back, the queue free.
    Released(TxFree<'d, Q, K, B, T, SIZE, N>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir(TxOnAir<'d, Q, K, B, T, SIZE, N>),
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge(TxOnAir<'d, Q, K, B, T, SIZE, N>),
}

/// A lent frame waiting for its descriptor's link.
struct Pending<const N: usize> {
    at: Index<N>,
    word: WifiTxDmaDescriptorControl,
    address: DmaWindowAddress,
}

impl<'d, Q, K, B, T, const SIZE: usize, const N: usize> TxFree<'d, Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// Put `first` and as many frames of `rest` as the table has room for
    /// on the air as one chain with `program`, each with its tag: each lent
    /// from its entry and linked to the next, the last link zero, then the
    /// queue published. What `rest` still holds stays the caller's.
    pub fn send<M, I, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        first: (TxLaid<B, SIZE>, T),
        mut rest: I,
        program: MacTxProgram,
    ) -> (TxOnAir<'d, Q, K, B, T, SIZE, N>, I)
    where
        M: MacPlacement,
        I: Iterator<Item = (TxLaid<B, SIZE>, T)>,
    {
        let TxQueueDevice { table, places, .. } = &mut *self.device;
        let mut lend = |at: Index<N>, (laid, tag): (TxLaid<B, SIZE>, T)| {
            let TxLaid {
                handle,
                first,
                word,
            } = laid;
            let span = handle.span();
            let (index, address) = arena.lend_at(handle, first);
            *at.slot(places) = Place::Lent { index, span, tag };
            Pending { at, word, address }
        };
        let mut pending = lend(Index::FIRST, first);
        for (at, frame) in Index::<N>::every().into_iter().skip(1).zip(rest.by_ref()) {
            let next = lend(at, frame);
            pending.at.entry(&table.descriptors.chain).publish_owned(
                pending.word,
                pending.address,
                Some(*at.entry(&table.links)),
            );
            pending = next;
        }
        pending.at.entry(&table.descriptors.chain).publish_owned(
            pending.word,
            pending.address,
            None,
        );
        let head = *Index::<N>::FIRST.entry(&table.links);
        mac.registers().start_chain_mac_tx(Q::INDEX, head, program);
        self.device.air = QueueIs::OnAir;
        (
            TxOnAir {
                device: self.device,
            },
            rest,
        )
    }
}

impl<'d, Q, K, B, T, const SIZE: usize, const N: usize> TxOnAir<'d, Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// The chain's end, if the MAC reports it: the queue's completion
    /// taken and acknowledged.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    pub fn ended<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> TxEnding<'d, Q, K, B, T, SIZE, N, MacTxCompletionObservation> {
        let taken = mac.registers().take_mac_tx_completion(Q::INDEX);
        self.end(taken, TxCompletion::Frame)
    }

    /// As [`Self::ended`], with the BlockAck the chain solicited.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    pub fn ended_with_block_ack<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> TxEnding<'d, Q, K, B, T, SIZE, N, MacHtAmpduCompletionObservation> {
        let taken = mac.registers().take_mac_block_ack_completion(Q::INDEX);
        self.end(taken, TxCompletion::BlockAck)
    }

    fn end<O: Copy>(
        self,
        taken: Option<O>,
        completion: impl FnOnce(O) -> TxCompletion,
    ) -> TxEnding<'d, Q, K, B, T, SIZE, N, O> {
        let Some(observation) = taken else {
            return Err(self);
        };
        self.device.air = QueueIs::Ended(completion(observation));
        Ok((
            TxEnded {
                device: self.device,
            },
            observation,
        ))
    }

    /// The vendor's abort of the queue for `cause`: when it found VALID set,
    /// every frame back to `each`, the queue free.
    pub fn abort<M, C, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        cause: MacTxAbortCause,
        counter: &C,
        each: impl FnMut(Handle<B>, T),
    ) -> TxAborted<'d, Q, K, B, T, SIZE, N>
    where
        M: MacPlacement,
        C: SettleCounter + ?Sized,
    {
        match abort_queue::<Q, M, C>(mac, cause, counter) {
            AbortIs::Released(aborted) => {
                give_back(
                    &mut self.device.places,
                    &ChainEnded::aborted(arena, aborted),
                    each,
                );
                self.device.air = QueueIs::Free;
                TxAborted::Released(TxFree {
                    device: self.device,
                })
            }
            AbortIs::OnAir => TxAborted::OnAir(self),
            AbortIs::NoEdge => TxAborted::NoEdge(self),
        }
    }
}

impl<'d, Q, K, B, T, const SIZE: usize, const N: usize> TxEnded<'d, Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// Detach the queue and give every frame back to `each`, with its tag,
    /// in the chain's order: the queue free.
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`]: ENABLE or VALID still set after the detach,
    /// which the hardware must not do: nothing given back, the queue still
    /// ended (a later settle detaches again), for the caller's indication;
    /// the stop's reset gives the chain back ([`TxQueueDevice::stop`]).
    pub fn settle<M: MacPlacement, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        each: impl FnMut(Handle<B>, T),
    ) -> Result<TxFree<'d, Q, K, B, T, SIZE, N>, MacTxDetachStuck> {
        let detached = detach_after_completion::<Q, M>(mac)?;
        give_back(
            &mut self.device.places,
            &ChainEnded::detached(arena, detached),
            each,
        );
        self.device.air = QueueIs::Free;
        Ok(TxFree {
            device: self.device,
        })
    }
}

/// Queue `Q` detached after its completion was taken: its ENABLE and VALID
/// read clear. Made only by [`detach_after_completion`], spent by
/// [`ChainEnded::detached`].
struct Detached<Q: TxQueue> {
    _queue: PhantomData<fn() -> Q>,
}

/// Detach queue `Q` after its completion was taken.
fn detach_after_completion<Q: TxQueue, M: MacPlacement>(
    mac: &mut WifiMacHal<'_, M>,
) -> Result<Detached<Q>, MacTxDetachStuck> {
    mac.registers().detach_completed_mac_tx(Q::INDEX)?;
    Ok(Detached {
        _queue: PhantomData,
    })
}

/// Queue `Q` aborted by the vendor's abort, which found VALID set and
/// disabled it. Made only by [`abort_queue`], spent by
/// [`ChainEnded::aborted`].
struct Aborted<Q: TxQueue> {
    _queue: PhantomData<fn() -> Q>,
}

/// What the vendor's abort of queue `Q` found.
enum AbortIs<Q: TxQueue> {
    /// VALID set: the queue disabled, its chain ended.
    Released(Aborted<Q>),
    /// VALID clear: the chain is on the air.
    OnAir,
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge,
}

/// The vendor's abort of queue `Q` for `cause`.
fn abort_queue<Q: TxQueue, M: MacPlacement, C: SettleCounter + ?Sized>(
    mac: &mut WifiMacHal<'_, M>,
    cause: MacTxAbortCause,
    counter: &C,
) -> AbortIs<Q> {
    match mac
        .registers()
        .abort_mac_tx(Q::INDEX, cause, counter, |_aborted| ())
    {
        MacTxAbortOutcome::Aborted(()) => AbortIs::Released(Aborted {
            _queue: PhantomData,
        }),
        MacTxAbortOutcome::OnAir => AbortIs::OnAir,
        MacTxAbortOutcome::NoEdge => AbortIs::NoEdge,
    }
}

/// A chain's end, observed: the MAC reads no buffer of the chain it held
/// any more. Made from one end's observation, taken by value, and lent to
/// the release of that chain, whole, in the same call of this module: one
/// observation, one release of the chain. Not returned and not stored.
struct ChainEnded<'a, B: Brand, const BYTES: usize> {
    arena: &'a Arena<B, BYTES>,
}

impl<'a, B: Brand, const BYTES: usize> ChainEnded<'a, B, BYTES> {
    /// The end after a completion: queue `Q` detached.
    fn detached<Q: TxQueue>(arena: &'a Arena<B, BYTES>, detached: Detached<Q>) -> Self {
        let Detached { .. } = detached;
        Self { arena }
    }

    /// The end by the vendor's abort that found VALID set.
    fn aborted<Q: TxQueue>(arena: &'a Arena<B, BYTES>, aborted: Aborted<Q>) -> Self {
        let Aborted { .. } = aborted;
        Self { arena }
    }

    /// The end by the MAC block's reset after a stop: queue `Q`'s part.
    fn queue_reset<Q: TxQueue>(arena: &'a Arena<B, BYTES>, reset: TxReset<Q>) -> Self {
        let TxReset { .. } = reset;
        Self { arena }
    }

    /// The handle of the buffer `index` that lay on the ended chain, its
    /// span as before its lending.
    fn reclaim(&self, index: BufferIndex<B>, span: Span<B>) -> Handle<B> {
        #[expect(unsafe_code, reason = "the transmit chain's release proof at its end")]
        // SAFETY: a `ChainEnded` is made only by one of the chain's ends,
        // each from its own observation taken by value, and lent to the
        // release of that chain in the same call:
        // - the detach after the completion read ENABLE and VALID clear
        //   (`Detached`, `HW_WIFIMAC_TX_DETACH_RELEASES_20261218`);
        // - the vendor's abort found VALID set and disabled the queue
        //   (`Aborted`, `HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`);
        // - the MAC block's reset after a stop, which ended every queue's
        //   chain (`TxReset<Q>`, `HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`,
        //   a chain of one; `HW_WIFIMAC_STOP_RESET_TX_CHAIN_UNCHANGED_20261220`,
        //   a chain of three with the stop request before the reset).
        // After each the MAC writes nothing into the chain it held and reads
        // nothing of it. `index` lay on that chain, and is passed once: the
        // device passes the places its send filled, each emptied in the same
        // call (`give_back`), and its state is written anew in that call
        // (the queue free, or the device vacated): the device's state, not a
        // type, as is that the lending is of this opening of the MAC (step
        // 13). The MAC only reads a transmit buffer: its bytes are the CPU's
        // as they were lent, over the handle's own span.
        let released = unsafe { Released::assume(index, span) };
        self.arena.reclaim(released)
    }
}
