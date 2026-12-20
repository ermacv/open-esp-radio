//! TRIAL (tasks/701, not for merge): one transmit queue as a device whose
//! state is its own plain data.
//!
//! The device owns queue `Q`'s chain of one seat, the table of the key `K`,
//! and the queue's state: free, a frame on the air, or that frame ended.
//! The state is a sum of plain data (`Copy`), written by assignment in this
//! module only. Nothing else holds a right of the queue or of the chain:
//! the build takes the two idle rights of the opening and they become the
//! state `Free`.
//!
//! A transition is reached through a view the device lends
//! ([`TxQueueDevice::now`]): the view copies, when it is made, what its
//! transitions need, and each transition writes the next state by
//! assignment and gives the next view. No transition reads the state again,
//! and no view exists for a state the device is not in.
//!
//! The body's custody while it is on the air is a record of the arena
//! ([`Lent`], `Copy`) inside the state. Its release is made once a lending:
//! by [`TxEndedNow::settle`], which writes `Free` in the same transition.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, Handle, Lent, Span};

use super::{
    Laid, TxChainIdle, TxChainKey, TxHoldRefused, TxMpdu, TxTable, detach_after_completion, lay,
    released_after_detach,
};
use crate::layouts::DmaWindow;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacPlacement, MacTxCompletionObservation, MacTxDetachStuck, MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use crate::radio::ieee80211::tx_queue::{TxIdle, TxQueue};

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

/// A frame on the air: its buffer's custody record, the span its handle
/// gave, and the caller's tag.
struct Flight<B: Brand, T> {
    lent: Lent<B>,
    span: Span<B>,
    tag: T,
}

impl<B: Brand, T: Copy> Clone for Flight<B, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, T: Copy> Copy for Flight<B, T> {}

/// The queue's state.
enum QueueIs<B: Brand, T> {
    Free,
    OnAir(Flight<B, T>),
    Ended(Flight<B, T>, MacTxCompletionObservation),
}

impl<B: Brand, T: Copy> Clone for QueueIs<B, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, T: Copy> Copy for QueueIs<B, T> {}

/// Queue `Q` with the chain of one seat of key `K`, over the arena `B`
/// whose buffers are `SIZE` bytes; `T` is what its caller keeps with a
/// frame on the air.
pub struct TxQueueDevice<Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    table: TxTable<K, 1>,
    air: QueueIs<B, T>,
    _queue: PhantomData<fn() -> Q>,
}

impl<Q, K, B, T, const SIZE: usize> TxQueueDevice<Q, K, B, T, SIZE>
where
    Q: TxQueue,
    K: TxChainKey<1>,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// The device, built in its place from the key's table and the two
    /// idle rights of the opening: the queue free.
    pub fn build(
        place: &mut MaybeUninit<Self>,
        table: TxTable<K, 1>,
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

    /// The queue now, as a view with its transitions.
    pub fn now(&mut self) -> TxQueueNow<'_, Q, K, B, T, SIZE> {
        let air = self.air;
        match air {
            QueueIs::Free => TxQueueNow::Free(TxFree { device: self }),
            QueueIs::OnAir(flight) => TxQueueNow::OnAir(TxOnAir {
                device: self,
                flight,
            }),
            QueueIs::Ended(flight, observation) => TxQueueNow::Ended(TxEndedNow {
                device: self,
                flight,
                observation,
            }),
        }
    }
}

/// The queue's state as a view: one variant a state, each with only its
/// transitions.
pub enum TxQueueNow<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    /// No frame: a send.
    Free(TxFree<'d, Q, K, B, T, SIZE>),
    /// A frame on the air: its end, when the MAC reports it.
    OnAir(TxOnAir<'d, Q, K, B, T, SIZE>),
    /// The frame ended: its settlement.
    Ended(TxEndedNow<'d, Q, K, B, T, SIZE>),
}

/// The free queue.
pub struct TxFree<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE>,
}

/// The queue with a frame on the air.
pub struct TxOnAir<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE>,
    flight: Flight<B, T>,
}

/// The queue whose frame ended.
pub struct TxEndedNow<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE>,
    flight: Flight<B, T>,
    observation: MacTxCompletionObservation,
}

/// A settled frame: the queue free, the buffer's handle and the tag.
pub struct TxSettled<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    /// The queue, free.
    pub free: TxFree<'d, Q, K, B, T, SIZE>,
    /// The buffer, the CPU's again.
    pub handle: Handle<B>,
    /// The frame's tag.
    pub tag: T,
}

/// A settlement: the frame settled, or the queue stuck.
pub type TxSettlement<'d, Q, K, B, T, const SIZE: usize> =
    Result<TxSettled<'d, Q, K, B, T, SIZE>, TxStuck<'d, Q, K, B, T, SIZE>>;

/// A detach that found the queue still holding its chain: the hardware's
/// fault, and the view of the ended queue, as it was.
pub struct TxStuck<'d, Q: TxQueue, K, B: Brand, T, const SIZE: usize> {
    /// ENABLE or VALID still read set.
    pub fault: MacTxDetachStuck,
    /// The queue, still ended: nothing was released.
    pub ended: TxEndedNow<'d, Q, K, B, T, SIZE>,
}

impl<'d, Q, K, B, T, const SIZE: usize> TxFree<'d, Q, K, B, T, SIZE>
where
    Q: TxQueue,
    K: TxChainKey<1>,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// Lend the frame `laid` to the MAC and start the queue on it with
    /// `program`; `tag` stays with the frame until its settlement.
    pub fn send<M: MacPlacement, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        laid: TxLaid<B, SIZE>,
        program: MacTxProgram,
        tag: T,
    ) -> TxOnAir<'d, Q, K, B, T, SIZE> {
        let TxLaid(Laid {
            handle,
            first,
            word,
        }) = laid;
        let span = handle.span();
        let (lent, address) = arena.lend_at(handle, first);
        let seat = Index::<1>::FIRST;
        let table = &self.device.table;
        seat.entry(&table.descriptors.chain)
            .publish_owned(word, address, None);
        mac.registers()
            .start_chain_mac_tx(Q::INDEX, *seat.entry(&table.links), program);
        let flight = Flight { lent, span, tag };
        self.device.air = QueueIs::OnAir(flight);
        TxOnAir {
            device: self.device,
            flight,
        }
    }
}

impl<'d, Q, K, B, T, const SIZE: usize> TxOnAir<'d, Q, K, B, T, SIZE>
where
    Q: TxQueue,
    B: Brand,
    T: Copy,
{
    /// The frame's tag.
    pub const fn tag(&self) -> T {
        self.flight.tag
    }

    /// The frame's end, if the MAC reports it: the completion taken.
    ///
    /// # Errors
    ///
    /// The view back: the MAC reports no end yet.
    pub fn ended<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> Result<TxEndedNow<'d, Q, K, B, T, SIZE>, Self> {
        let Some(observation) = mac.registers().take_mac_tx_completion(Q::INDEX) else {
            return Err(self);
        };
        self.device.air = QueueIs::Ended(self.flight, observation);
        Ok(TxEndedNow {
            device: self.device,
            flight: self.flight,
            observation,
        })
    }
}

impl<'d, Q, K, B, T, const SIZE: usize> TxEndedNow<'d, Q, K, B, T, SIZE>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    T: Copy,
{
    /// The frame's tag.
    pub const fn tag(&self) -> T {
        self.flight.tag
    }

    /// What the MAC reported of the frame's end.
    pub const fn observation(&self) -> MacTxCompletionObservation {
        self.observation
    }

    /// Detach the queue: the buffer's handle back, as its span was before
    /// the lending, with the tag, and the queue free.
    ///
    /// # Errors
    ///
    /// [`TxStuck`]: ENABLE or VALID still read set, which the hardware must
    /// not do; the queue stays ended and its buffer lent, for the stop.
    pub fn settle<M: MacPlacement, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
    ) -> TxSettlement<'d, Q, K, B, T, SIZE> {
        let detached = match detach_after_completion::<Q, M>(mac) {
            Ok(detached) => detached,
            Err(fault) => return Err(TxStuck { fault, ended: self }),
        };
        let Flight { lent, span, tag } = self.flight;
        // The state was `Ended(flight)` when this view was made and is
        // written `Free` here, in the release's transition: one release a
        // lending.
        let handle = arena.reclaim(released_after_detach(&detached, lent, span));
        self.device.air = QueueIs::Free;
        Ok(TxSettled {
            free: TxFree {
                device: self.device,
            },
            handle,
            tag,
        })
    }
}
