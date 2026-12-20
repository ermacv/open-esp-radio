//! TRIAL (tasks/701, the second trial, not for merge): one transmit queue
//! and its chain's table as a device whose state is its own plain data.
//!
//! The device is queue `Q` with the table of the key `K`, `N` descriptors:
//! a chain of up to `N` frames goes on that queue, and the table on no
//! other. Its build takes the queue's idle right of the opening, the
//! table and the chain's idle; its stop takes the queue's part of the MAC
//! block's reset and gives the table and the chain's idle back.
//!
//! The queue's state is a sum of plain data, written by assignment in this
//! module only: free, a chain on the air, or that chain ended. No right
//! rests in it between two events: a chain's lanes hold data (which
//! buffer, the span its handle gave, the caller's tag). The right to take
//! the buffers back is made by the hardware's observation (the detach, the
//! abort that found VALID set, the reset) and spent on the chain whole in
//! the same call, by value.
//!
//! A transition is reached through a view the device lends
//! ([`TxQueueDevice::now`]): the view copies, when it is made, what its
//! transitions need, and each transition writes the next state by
//! assignment and gives the next view. No transition reads the state again,
//! and no view exists for a state the device is not in.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, BufferIndex, Handle, Span};
use oer_portable_settle::SettleCounter;

use super::{
    AbortIs, ChainEnded, Laid, TxChainIdle, TxChainKey, TxHoldRefused, TxMpdu, TxTable,
    abort_queue, detach_after_completion, lay,
};
use crate::layouts::{DmaWindow, DmaWindowAddress, WifiTxDmaDescriptorControl};
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacPlacement, MacTxAbortCause, MacTxCompletionObservation, MacTxDetachStuck, MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use crate::radio::ieee80211::tx_queue::{TxIdle, TxQueue, TxReset};

/// A frame laid out in its buffer, the CPU's: what a send takes.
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

/// One descriptor's lane of a chain on the air.
enum Lane<B: Brand, T> {
    /// No frame: the chain is shorter than the table.
    Unused,
    /// A frame: which buffer was lent, the span its handle gave, the
    /// caller's tag.
    Lent {
        index: BufferIndex<B>,
        span: Span<B>,
        tag: T,
    },
}

impl<B: Brand, T: Copy> Clone for Lane<B, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, T: Copy> Copy for Lane<B, T> {}

/// A chain on the queue, its frames in their lanes in the chain's order,
/// the first lane always a frame.
struct Chain<B: Brand, T, const N: usize> {
    lanes: [Lane<B, T>; N],
}

impl<B: Brand, T: Copy, const N: usize> Clone for Chain<B, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, T: Copy, const N: usize> Copy for Chain<B, T, N> {}

impl<B: Brand, T: Copy, const N: usize> Chain<B, T, N> {
    /// Every frame's buffer back to `each`, with its tag, in the chain's
    /// order: the end `ended` spent on the chain whole.
    fn give_back<const BYTES: usize>(
        self,
        ended: &ChainEnded<'_, B, BYTES>,
        mut each: impl FnMut(Handle<B>, T),
    ) {
        for lane in self.lanes {
            if let Lane::Lent { index, span, tag } = lane {
                each(ended.reclaim(index, span), tag);
            }
        }
    }
}

/// The queue's state.
enum QueueIs<B: Brand, T, const N: usize> {
    Free,
    OnAir(Chain<B, T, N>),
    Ended(Chain<B, T, N>, MacTxCompletionObservation),
}

impl<B: Brand, T: Copy, const N: usize> Clone for QueueIs<B, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, T: Copy, const N: usize> Copy for QueueIs<B, T, N> {}

/// Queue `Q` with the table of the key `K`, `N` descriptors, over buffers
/// of `B` of `SIZE` bytes; `T` is the caller's tag of a frame.
pub struct TxQueueDevice<Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    table: TxTable<K, N>,
    air: QueueIs<B, T, N>,
    _queue: PhantomData<fn() -> Q>,
}

impl<Q, K, B, T, const SIZE: usize, const N: usize> TxQueueDevice<Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    K: TxChainKey<N>,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// The device, built in its place from the queue's idle right of the
    /// opening, the table and the chain's idle: every descriptor zero, the
    /// queue free. The rights end here: the device's state says the rest.
    pub fn build(
        place: &mut MaybeUninit<Self>,
        table: TxTable<K, N>,
        chain: TxChainIdle<K>,
        queue: TxIdle<Q>,
    ) -> Occupied<'_, Self> {
        let TxChainIdle { .. } = chain;
        let TxIdle { .. } = queue;
        for descriptor in &table.descriptors.chain {
            descriptor.clear();
        }
        Occupied::fill(
            place,
            Self {
                table,
                air: QueueIs::Free,
                _queue: PhantomData,
            },
        )
    }

    /// The queue now: the view of its one state.
    pub fn now(&mut self) -> TxQueueNow<'_, Q, K, B, T, SIZE, N> {
        match self.air {
            QueueIs::Free => TxQueueNow::Free(TxFree { device: self }),
            QueueIs::OnAir(chain) => TxQueueNow::OnAir(TxOnAir {
                device: self,
                chain,
            }),
            QueueIs::Ended(chain, observation) => TxQueueNow::Ended(TxEndedNow {
                device: self,
                chain,
                observation,
            }),
        }
    }

    /// The device's stop after the MAC block's reset: a chain on the air or
    /// ended goes back to `each`, frame by frame, by the reset's part of
    /// this queue; the table and the chain's idle back, and the place,
    /// empty. The reset's part ends the queue's right of the opening, which
    /// the build took.
    pub fn stop<'p, const BYTES: usize>(
        device: Occupied<'p, Self>,
        arena: &Arena<B, BYTES>,
        reset: TxReset<Q>,
        each: impl FnMut(Handle<B>, T),
    ) -> (TxTable<K, N>, TxChainIdle<K>, &'p mut MaybeUninit<Self>) {
        let (Self { table, air, .. }, place) = device.vacate();
        let ended = ChainEnded::queue_reset(arena, reset);
        match air {
            QueueIs::Free => {}
            QueueIs::OnAir(chain) | QueueIs::Ended(chain, _) => chain.give_back(&ended, each),
        }
        (table, TxChainIdle { _key: PhantomData }, place)
    }
}

/// The view of the queue in its one state.
pub enum TxQueueNow<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    /// No chain: a send.
    Free(TxFree<'d, Q, K, B, T, SIZE, N>),
    /// A chain on the air.
    OnAir(TxOnAir<'d, Q, K, B, T, SIZE, N>),
    /// The chain ended: its settlement.
    Ended(TxEndedNow<'d, Q, K, B, T, SIZE, N>),
}

/// The free queue's view.
pub struct TxFree<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
}

/// The view of the queue with a chain on the air.
pub struct TxOnAir<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
    chain: Chain<B, T, N>,
}

/// The view of the queue whose chain ended.
pub struct TxEndedNow<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
    chain: Chain<B, T, N>,
    observation: MacTxCompletionObservation,
}

/// What the abort of the chain on the air gave.
pub enum TxAbortNow<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize, const N: usize> {
    /// VALID was set: the queue disabled, every frame given back, the queue
    /// free.
    Released(TxFree<'d, Q, K, B, T, SIZE, N>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir(TxOnAir<'d, Q, K, B, T, SIZE, N>),
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge(TxOnAir<'d, Q, K, B, T, SIZE, N>),
}

/// A lent frame waiting for its descriptor: its lane, the descriptor's
/// word and the buffer's address.
struct Pending<const N: usize> {
    at: Index<N>,
    word: WifiTxDmaDescriptorControl,
    address: DmaWindowAddress,
}

impl<'d, Q, K, B, T, const SIZE: usize, const N: usize> TxFree<'d, Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    K: TxChainKey<N>,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// Put `first` and the frames of `rest`, as many as the table has
    /// descriptors after it, on the air as one chain with `program`, each
    /// with its tag. What `rest` still holds stays the caller's.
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
        let table = &self.device.table;
        let mut lanes = [Lane::Unused; N];
        let mut lend = |at: Index<N>, (TxLaid(laid), tag): (TxLaid<B, SIZE>, T)| {
            let Laid {
                handle,
                first,
                word,
            } = laid;
            let span = handle.span();
            let (index, address) = arena.lend_at(handle, first);
            *at.slot(&mut lanes) = Lane::Lent { index, span, tag };
            Pending { at, word, address }
        };
        // Each descriptor is written once its successor is known: the last
        // one's link zero.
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
        let chain = Chain { lanes };
        self.device.air = QueueIs::OnAir(chain);
        (
            TxOnAir {
                device: self.device,
                chain,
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
    /// The chain's end, if the MAC reports it: its completion taken.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    pub fn ended<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> Result<TxEndedNow<'d, Q, K, B, T, SIZE, N>, Self> {
        let Some(observation) = mac.registers().take_mac_tx_completion(Q::INDEX) else {
            return Err(self);
        };
        self.device.air = QueueIs::Ended(self.chain, observation);
        Ok(TxEndedNow {
            device: self.device,
            chain: self.chain,
            observation,
        })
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
    ) -> TxAbortNow<'d, Q, K, B, T, SIZE, N>
    where
        M: MacPlacement,
        C: SettleCounter + ?Sized,
    {
        match abort_queue::<Q, M, C>(mac, cause, counter) {
            AbortIs::Released(aborted) => {
                self.chain
                    .give_back(&ChainEnded::aborted(arena, aborted), each);
                self.device.air = QueueIs::Free;
                TxAbortNow::Released(TxFree {
                    device: self.device,
                })
            }
            AbortIs::OnAir => TxAbortNow::OnAir(self),
            AbortIs::NoEdge => TxAbortNow::NoEdge(self),
        }
    }
}

impl<'d, Q, K, B, T, const SIZE: usize, const N: usize> TxEndedNow<'d, Q, K, B, T, SIZE, N>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// What the completion reported.
    pub const fn observation(&self) -> MacTxCompletionObservation {
        self.observation
    }

    /// Detach the queue and give every frame back to `each`, with its tag:
    /// the queue free.
    ///
    /// # Errors
    ///
    /// The detach found ENABLE or VALID still set, which the hardware must
    /// not do: nothing is given back, the state stays ended and the view is
    /// spent. The caller indicates it to the core that owns its life; the
    /// MAC block's reset at the stop gives the chain back.
    pub fn settle<M: MacPlacement, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        each: impl FnMut(Handle<B>, T),
    ) -> Result<TxFree<'d, Q, K, B, T, SIZE, N>, MacTxDetachStuck> {
        let detached = detach_after_completion::<Q, M>(mac)?;
        self.chain
            .give_back(&ChainEnded::detached(arena, detached), each);
        self.device.air = QueueIs::Free;
        Ok(TxFree {
            device: self.device,
        })
    }
}
