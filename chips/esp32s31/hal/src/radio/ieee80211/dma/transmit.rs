//! A transmit queue's chain over the arena: its descriptors, the frames
//! laid out in their buffers and the atoms that lend them to one queue and
//! take them back.
//!
//! A chain is `N` seats, one descriptor each, for one queue `Q`. A seat is
//! empty, holds a frame the CPU laid out in its buffer ([`TxChain::hold`]),
//! or has lent that buffer to the MAC. A start ([`TxChain::start`]) takes
//! the queue's idle right ([`TxIdle`]), lends every held frame in seat
//! order, one descriptor each, linked in that order with the last one's
//! link zero, and publishes the queue: the right it gives back is busy
//! ([`TxBusy`]). Each of the chain's three ends takes the busy right and
//! makes every lent seat held again, its frame as it was laid out:
//!
//! - the completion taken, then the queue detached
//!   (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`);
//! - the vendor's abort that found VALID set
//!   (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`); an abort that found
//!   it clear leaves the chain on the air, busy;
//! - the MAC block's reset after a stop
//!   (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`), whose part for the
//!   queue ([`TxReset`]) takes its right, idle or busy.
//!
//! A held frame stays in its seat for another start until its holder takes
//! its buffer's handle back ([`TxChain::give_back`]). No seat is read to
//! learn whether the MAC holds it: the queue's right is that proof, and a
//! seat lent is never given back without one of the three ends.

use core::marker::PhantomData;
use core::mem::{MaybeUninit, replace};

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, Handle, Lent, Released, Span};
use oer_portable_settle::SettleCounter;

use crate::layouts::{DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorControl};
use crate::radio::ieee80211::dma::descriptor::{TxDescriptor, tx_owned_word};
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::registers::{
    MacHtAmpduCompletionObservation, MacPlacement, MacTxAbortCause, MacTxAbortOutcome,
    MacTxCompletionObservation, MacTxDetachStuck, MacTxProgram, WifiRadioRegisters,
};
use crate::radio::ieee80211::tx_frame::{
    TX_ENTRY_BYTES, TxCapacity, TxEntry, TxFrame, TxFrameRefused,
};
use crate::radio::ieee80211::tx_queue::{TxBusy, TxIdle, TxQueue, TxReset, TxRight};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;
use crate::types::MacTxQueueIndex;

#[cfg(test)]
mod tests;

/// The descriptors of a transmit chain. Placed by the image (`dma_static!`).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxDescriptors<const N: usize> {
    chain: [TxDescriptor; N],
}

/// What the chain asks of the MAC's transmit queues.
///
/// Sealed: [`WifiRadioRegisters`] is its implementation, and this module's
/// host tests model the queues behind it.
pub trait TxEngine: sealed::Sealed {
    /// Program `queue` for the chain at `head` and publish it.
    fn start(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor>,
        program: MacTxProgram,
    );
    /// The queue's completion, acknowledged, if its edge is pending.
    fn completion(&mut self, queue: MacTxQueueIndex) -> Option<MacTxCompletionObservation>;
    /// The queue's completion with the BlockAck it solicited, acknowledged,
    /// if its edge is pending.
    fn block_ack_completion(
        &mut self,
        queue: MacTxQueueIndex,
    ) -> Option<MacHtAmpduCompletionObservation>;
    /// Disable the queue after its completion; ENABLE and VALID read clear.
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`]: a bit still set.
    fn detach(&mut self, queue: MacTxQueueIndex) -> Result<(), MacTxDetachStuck>;
    /// The vendor's abort of the queue.
    fn abort<K: SettleCounter + ?Sized>(
        &mut self,
        queue: MacTxQueueIndex,
        cause: MacTxAbortCause,
        counter: &K,
    ) -> Abort;
}

/// What the vendor's abort found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Abort {
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge,
    /// VALID was clear: the chain is on the air.
    OnAir,
    /// VALID was set: the queue is disabled.
    Aborted,
}

mod sealed {
    pub trait Sealed {}
    impl<M: crate::radio::ieee80211::registers::MacPlacement> Sealed
        for crate::radio::ieee80211::registers::WifiRadioRegisters<M>
    {
    }
    #[cfg(test)]
    impl Sealed for super::tests::ModelQueues {}
}

impl<M: MacPlacement> TxEngine for WifiRadioRegisters<M> {
    fn start(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor>,
        program: MacTxProgram,
    ) {
        self.start_chain_mac_tx(queue, head, program);
    }

    fn completion(&mut self, queue: MacTxQueueIndex) -> Option<MacTxCompletionObservation> {
        self.take_mac_tx_completion(queue)
    }

    fn block_ack_completion(
        &mut self,
        queue: MacTxQueueIndex,
    ) -> Option<MacHtAmpduCompletionObservation> {
        self.take_mac_block_ack_completion(queue)
    }

    fn detach(&mut self, queue: MacTxQueueIndex) -> Result<(), MacTxDetachStuck> {
        self.detach_completed_mac_tx(queue)
    }

    fn abort<K: SettleCounter + ?Sized>(
        &mut self,
        queue: MacTxQueueIndex,
        cause: MacTxAbortCause,
        counter: &K,
    ) -> Abort {
        match self.abort_mac_tx(queue, cause, counter, |_aborted| ()) {
            MacTxAbortOutcome::NoEdge => Abort::NoEdge,
            MacTxAbortOutcome::OnAir => Abort::OnAir,
            MacTxAbortOutcome::Aborted(()) => Abort::Aborted,
        }
    }
}

/// The chain's descriptor table had no DMA address in its space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unplaced;

/// A chain's descriptor table, placed once: its descriptors, held
/// exclusively, and their DMA addresses.
pub struct TxTable<const N: usize> {
    descriptors: &'static mut TxDescriptors<N>,
    /// Each descriptor's own address.
    links: [DmaRef<WifiTxDmaDescriptor>; N],
}

impl<const N: usize> TxTable<N> {
    /// Project the placed table in the space `S`, once.
    ///
    /// # Errors
    ///
    /// [`Unplaced`] when it has no DMA address there: the placement comes back
    /// whole, and nothing was written.
    pub fn place<S: DmaSpace>(
        table: Placed<TxDescriptors<N>>,
    ) -> Result<Self, (Unplaced, Placed<TxDescriptors<N>>)> {
        let projected = PlacementProjection::try_with::<S, _, _>(table, |table, projection| {
            let addresses = projection.table(table.chain.iter().map(TxDescriptor::layout))?;
            let mut links = [addresses.first(); N];
            for (link, descriptor) in links.iter_mut().zip(&table.chain) {
                *link = projection.link(descriptor.layout())?;
            }
            Ok(links)
        });
        match projected {
            Ok((descriptors, links)) => Ok(Self { descriptors, links }),
            Err((_, table)) => Err((Unplaced, table)),
        }
    }
}

/// What a chain is made of while it is not built: its table and its arena.
pub struct TxChainParts<B: Brand, const BYTES: usize, const N: usize> {
    pub table: TxTable<N>,
    pub arena: Arena<B, BYTES>,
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

/// Why a chain did not take a frame: its handle comes back with it, the
/// buffer's bytes unwritten.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxHoldRefused {
    /// Every seat holds a frame.
    Full,
    /// The MPDU begins less than the entry's eight bytes into the handle's
    /// bytes.
    NoEntryRoom,
    /// The layout refused the frame.
    Frame(TxFrameRefused),
    /// The descriptor's capacity is wider than its field.
    Capacity,
}

/// A frame laid out in its buffer, the CPU's.
struct Laid<B: Brand, const SIZE: usize> {
    handle: Handle<B>,
    /// The entry's first byte in the buffer: where the MAC begins to read.
    first: Index<SIZE>,
    /// The descriptor's word 0: its capacity, the transfer, owned and last.
    word: WifiTxDmaDescriptorControl,
}

/// A frame lent to the MAC: what it was before its lending.
struct OnLoan<B: Brand, const SIZE: usize> {
    lent: Lent<B>,
    /// The handle's span before the lending, which its release gives back.
    span: Span<B>,
    first: Index<SIZE>,
    word: WifiTxDmaDescriptorControl,
}

/// A chain's seat.
enum Seat<B: Brand, const SIZE: usize> {
    Empty,
    Held(Laid<B, SIZE>),
    Lent(OnLoan<B, SIZE>),
}

/// A taken completion of queue `Q`, which the detach takes.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxCompleted;
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::Queue0;
/// let _made = TxCompleted::<Queue0> { _queue: core::marker::PhantomData };
/// ```
#[must_use = "the detach after a completion takes it"]
pub struct TxCompleted<Q: TxQueue> {
    _queue: PhantomData<fn() -> Q>,
}

/// What the abort of a chain gave.
#[must_use = "a queue's right is given back to the reset of its opening"]
pub enum TxAborted<Q: TxQueue> {
    /// VALID was set: the queue is disabled and every seat held again.
    Released(TxIdle<Q>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir(TxBusy<Q>),
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge(TxBusy<Q>),
}

/// One queue's transmit chain: `N` seats over the arena `B`, whose
/// buffers are `SIZE` bytes each.
///
/// The seats' order is the chain's order on the air: `start` links the
/// held seats in their order, and `hold` takes the seat after the last
/// one not empty, so the order of the seats is the order of the holds. A
/// seat emptied in the middle by [`Self::give_back`] is a hole the links
/// pass over; no hold fills it while a later seat is not empty.
pub struct TxChain<B: Brand, const BYTES: usize, const SIZE: usize, const N: usize, Q: TxQueue> {
    table: TxTable<N>,
    arena: Arena<B, BYTES>,
    seats: [Seat<B, SIZE>; N],
    queue: PhantomData<fn() -> Q>,
}

impl<B, const BYTES: usize, const SIZE: usize, const N: usize, Q> TxChain<B, BYTES, SIZE, N, Q>
where
    B: Brand<Window = DmaWindow>,
    Q: TxQueue,
{
    /// The chain, built in its place from its parts: every seat empty,
    /// every descriptor zero.
    pub fn build(
        place: &mut MaybeUninit<Self>,
        parts: TxChainParts<B, BYTES, N>,
    ) -> Occupied<'_, Self> {
        let TxChainParts { table, arena } = parts;
        for descriptor in &table.descriptors.chain {
            descriptor.clear();
        }
        Occupied::fill(
            place,
            Self {
                table,
                arena,
                seats: core::array::from_fn(|_| Seat::Empty),
                queue: PhantomData,
            },
        )
    }

    /// The arena the chain's buffers belong to: a held handle's bytes are
    /// written through it before [`Self::hold`].
    pub const fn arena(&self) -> &Arena<B, BYTES> {
        &self.arena
    }

    /// Lay the frame `mpdu` out in `handle`'s buffer (the entry before it,
    /// the MIC and FCS room after it zeroed) and hold it in the seat after
    /// the last one not empty: the next start lends it after every frame
    /// held before it.
    ///
    /// # Errors
    ///
    /// [`TxHoldRefused`] with the handle, its bytes unwritten.
    pub fn hold(
        &mut self,
        mut handle: Handle<B>,
        mpdu: TxMpdu,
        entry: TxEntry,
        capacity: TxCapacity,
    ) -> Result<Index<N>, (TxHoldRefused, Handle<B>)> {
        let after_last = self
            .seats
            .iter()
            .rposition(|seat| !matches!(seat, Seat::Empty))
            .map_or(Some(0), |last| last.checked_add(1));
        let Some(at) = after_last.and_then(|at| Index::<N>::new(at).ok()) else {
            return Err((TxHoldRefused::Full, handle));
        };
        let Some(entry_at) = mpdu.at.checked_sub(TX_ENTRY_BYTES) else {
            return Err((TxHoldRefused::NoEntryRoom, handle));
        };
        let start = handle.span().start();
        let laid = match self.arena.bytes_mut(&mut handle).get_mut(entry_at..) {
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
            Err(refused) => return Err((TxHoldRefused::Frame(refused), handle)),
        };
        // The frame was laid out from `entry_at`, so that byte is the
        // buffer's: an index past it would have left no room to lay out.
        let Some(first) = start
            .checked_add(entry_at)
            .and_then(|first| Index::<SIZE>::new(first).ok())
        else {
            return Err((TxHoldRefused::Frame(TxFrameRefused::BufferTooSmall), handle));
        };
        let Some(word) = tx_owned_word(frame.descriptor_capacity(), frame.transfer_length()) else {
            return Err((TxHoldRefused::Capacity, handle));
        };
        *at.slot(&mut self.seats) = Seat::Held(Laid {
            handle,
            first,
            word,
        });
        Ok(at)
    }

    /// The handle of the frame held at `at`, its seat empty again; `None`
    /// when the seat is empty or lent.
    pub fn give_back(&mut self, at: Index<N>) -> Option<Handle<B>> {
        let seat = at.slot(&mut self.seats);
        match replace(seat, Seat::Empty) {
            Seat::Held(Laid { handle, .. }) => Some(handle),
            kept => {
                *seat = kept;
                None
            }
        }
    }

    /// Lend every held frame, in seat order, and start queue `Q` on them with
    /// `program`: the descriptors written last to first, each linked to the
    /// next lent one and the last one's link zero, then the queue programmed
    /// and published.
    ///
    /// # Errors
    ///
    /// The idle right back when no seat holds a frame: nothing was written.
    pub fn start<E: TxEngine>(
        &mut self,
        engine: &mut E,
        idle: TxIdle<Q>,
        program: MacTxProgram,
    ) -> Result<TxBusy<Q>, TxIdle<Q>> {
        let arena = &self.arena;
        let mut next: Option<DmaRef<WifiTxDmaDescriptor>> = None;
        let lanes = self
            .seats
            .iter_mut()
            .zip(self.table.descriptors.chain.iter().zip(&self.table.links));
        for (seat, (descriptor, link)) in lanes.rev() {
            *seat = match replace(seat, Seat::Empty) {
                Seat::Held(Laid {
                    handle,
                    first,
                    word,
                }) => {
                    let span = handle.span();
                    let (lent, address) = arena.lend_at(handle, first);
                    descriptor.publish_owned(word, address, next);
                    next = Some(*link);
                    Seat::Lent(OnLoan {
                        lent,
                        span,
                        first,
                        word,
                    })
                }
                kept => kept,
            };
        }
        let Some(head) = next else {
            return Err(idle);
        };
        let TxIdle { .. } = idle;
        engine.start(Q::INDEX, head, program);
        Ok(TxBusy::new())
    }

    /// The queue's completion, acknowledged, if its edge is pending, with
    /// the proof the detach takes.
    pub fn completion<E: TxEngine>(
        &mut self,
        engine: &mut E,
        busy: &TxBusy<Q>,
    ) -> Option<(MacTxCompletionObservation, TxCompleted<Q>)> {
        let TxBusy { .. } = busy;
        let observation = engine.completion(Q::INDEX)?;
        Some((
            observation,
            TxCompleted {
                _queue: PhantomData,
            },
        ))
    }

    /// The queue's completion with the BlockAck it solicited, acknowledged,
    /// if its edge is pending, with the proof the detach takes.
    pub fn block_ack_completion<E: TxEngine>(
        &mut self,
        engine: &mut E,
        busy: &TxBusy<Q>,
    ) -> Option<(MacHtAmpduCompletionObservation, TxCompleted<Q>)> {
        let TxBusy { .. } = busy;
        let observation = engine.block_ack_completion(Q::INDEX)?;
        Some((
            observation,
            TxCompleted {
                _queue: PhantomData,
            },
        ))
    }

    /// Detach the queue after its completion: every lent seat held again,
    /// and the idle right.
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`] with the busy right: the queue's ENABLE or VALID
    /// still read set, which the hardware must not do; the chain stays lent
    /// for the stop's reset.
    pub fn detach<E: TxEngine>(
        &mut self,
        engine: &mut E,
        busy: TxBusy<Q>,
        completed: TxCompleted<Q>,
    ) -> Result<TxIdle<Q>, (MacTxDetachStuck, TxBusy<Q>)> {
        let TxCompleted { .. } = completed;
        match engine.detach(Q::INDEX) {
            Ok(()) => {
                let TxBusy { .. } = busy;
                self.release(|lent, span| {
                    #[expect(
                        unsafe_code,
                        reason = "the transmit chain's release proof after its detach"
                    )]
                    // SAFETY: the completion of queue `Q` was taken and its
                    // detach read ENABLE and VALID clear, after which the MAC
                    // wrote nothing into the chain and read nothing of it
                    // (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`). A seat is
                    // lent only by `start`, which took `Q`'s idle right and
                    // gave the busy one this detach took, so every lent seat
                    // lies on that chain. That the right is of this opening
                    // of the MAC is an assumption no type holds until step 13.
                    // The MAC only reads a transmit buffer: its bytes are the
                    // CPU's as they were lent, over the handle's own span.
                    unsafe {
                        Released::assume(lent, span)
                    }
                });
                Ok(TxIdle::new())
            }
            Err(stuck) => Err((stuck, busy)),
        }
    }

    /// The vendor's abort of the queue: when it found VALID set, every lent
    /// seat held again.
    pub fn abort<E: TxEngine, K: SettleCounter + ?Sized>(
        &mut self,
        engine: &mut E,
        busy: TxBusy<Q>,
        cause: MacTxAbortCause,
        counter: &K,
    ) -> TxAborted<Q> {
        match engine.abort(Q::INDEX, cause, counter) {
            Abort::Aborted => {
                let TxBusy { .. } = busy;
                self.release(|lent, span| {
                    #[expect(
                        unsafe_code,
                        reason = "the transmit chain's release proof after its abort"
                    )]
                    // SAFETY: the vendor's abort of queue `Q` found VALID set
                    // and disabled the queue, after which the MAC wrote
                    // nothing into the chain and read nothing of it
                    // (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`). A seat
                    // is lent only by `start`, which took `Q`'s idle right and
                    // gave the busy one this abort took, so every lent seat
                    // lies on that chain. That the right is of this opening
                    // of the MAC is an assumption no type holds until step 13.
                    // The MAC only reads a transmit buffer: its bytes are the
                    // CPU's as they were lent, over the handle's own span.
                    unsafe {
                        Released::assume(lent, span)
                    }
                });
                TxAborted::Released(TxIdle::new())
            }
            Abort::OnAir => TxAborted::OnAir(busy),
            Abort::NoEdge => TxAborted::NoEdge(busy),
        }
    }

    /// The MAC block's reset after a stop ended the queue's chain: every
    /// lent seat held again; the queue's right, idle or busy, goes with the
    /// reset's part.
    pub fn reclaim(&mut self, reset: TxReset<Q>, right: TxRight<Q>) {
        let TxReset { .. } = reset;
        match right {
            TxRight::Idle(TxIdle { .. }) | TxRight::Busy(TxBusy { .. }) => {}
        }
        self.release(|lent, span| {
            #[expect(
                unsafe_code,
                reason = "the transmit chain's release proof after the MAC's reset"
            )]
            // SAFETY: the MAC block's reset after a stop ended queue `Q`'s
            // chain and the MAC writes nothing into it
            // (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`). A seat is lent
            // only by `start`, which took `Q`'s idle right; that right, idle
            // or busy, came here with the reset's part of `Q`, so every lent
            // seat lies on a chain the reset ended. That the part and the
            // right are of this opening of the MAC is an assumption no type
            // holds until step 13. The MAC only reads a transmit buffer: its
            // bytes are the CPU's as they were lent, over the handle's own
            // span.
            unsafe {
                Released::assume(lent, span)
            }
        });
    }

    /// The chain taken apart after the MAC block's reset: every frame's
    /// handle to `home`, the table and the arena back, and the place, empty.
    pub fn take_apart<'p>(
        chain: Occupied<'p, Self>,
        reset: TxReset<Q>,
        right: TxRight<Q>,
        mut home: impl FnMut(Handle<B>),
    ) -> (TxChainParts<B, BYTES, N>, &'p mut MaybeUninit<Self>) {
        let (mut chain, place) = chain.vacate();
        chain.reclaim(reset, right);
        let TxChain {
            table,
            arena,
            seats,
            ..
        } = chain;
        for seat in seats {
            if let Seat::Held(Laid { handle, .. }) = seat {
                home(handle);
            }
        }
        (TxChainParts { table, arena }, place)
    }

    /// Every lent seat held again, its handle's span as before its lending,
    /// by the release proof of the end that calls it.
    fn release(&mut self, mut proof: impl FnMut(Lent<B>, Span<B>) -> Released<B>) {
        let arena = &self.arena;
        for seat in &mut self.seats {
            *seat = match replace(seat, Seat::Empty) {
                Seat::Lent(OnLoan {
                    lent,
                    span,
                    first,
                    word,
                }) => Seat::Held(Laid {
                    handle: arena.reclaim(proof(lent, span)),
                    first,
                    word,
                }),
                kept => kept,
            };
        }
    }
}
