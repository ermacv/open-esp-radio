//! TRIAL (tasks/701, the form of a133f75f; not for merge): one transmit
//! queue as the port gives it, the frame staying in its slot.
//!
//! A buffer is lent to the queue once, when its frame is filled: the
//! lending's receipt ([`FreeQueue::Receipt`]) is not copyable and lies with
//! the frame above the port until the frame is delivered or withdrawn. A
//! receipt has its place among the port's buffers ([`Placed`]), so a frame
//! lies in its buffer's slot. The free queue's view alone writes into a
//! waiting frame (Retry) and releases a buffer; a send takes the frames by
//! reference, one at a time, and starts. While a chain is on the air no
//! such view exists. The device keeps the chain's count and the logical
//! queue `L` it was sent from, and answers both at its settlement.

use oer_portable_bounded::Index;

/// A lent buffer's receipt and its place among the port's `N` buffers:
/// two receipts held at once have two places, a buffer being lent once.
pub trait Placed<const N: usize> {
    /// The buffer's place.
    fn place(&self) -> Index<N>;
}

/// The queue's air now: one view a state.
pub enum AirNow<F, A, E> {
    /// No chain on the air: the free queue's view.
    Free(F),
    /// A chain on the air.
    OnAir(A),
    /// The chain ended: its settlement.
    Ended(E),
}

/// The air of the port `P` now, its views lent for `'p`.
pub type AirOf<'p, P, L> = AirNow<
    <P as QueuePort<L>>::Free<'p>,
    <P as QueuePort<L>>::OnAir<'p>,
    <P as QueuePort<L>>::Ended<'p>,
>;

/// A port of one transmit queue whose chains are sent from a logical
/// queue named `L`.
pub trait QueuePort<L: Copy> {
    /// The free queue.
    type Free<'p>: FreeQueue<L, OnAir = Self::OnAir<'p>>
    where
        Self: 'p;
    /// A chain on the air.
    type OnAir<'p>: OnAirChain<Ended = Self::Ended<'p>>
    where
        Self: 'p;
    /// The ended chain.
    type Ended<'p>: EndedChain<L, Free = Self::Free<'p>>
    where
        Self: 'p;

    /// The air now.
    fn queue(&mut self) -> AirOf<'_, Self, L>;
}

/// The free queue's view: what writes into a waiting frame, releases a
/// buffer and starts a chain.
pub trait FreeQueue<L>: Sized {
    /// The receipt of a buffer lent to this queue.
    type Receipt;
    /// A buffer the CPU holds.
    type Handle;
    /// The chain on the air.
    type OnAir;

    /// Ready a frame the hardware sent for another send: its Retry bit set
    /// (IEEE 802.11-2020 9.2.4.1.6).
    fn mark_retry(&mut self, frame: &Self::Receipt);

    /// The buffer of a frame that leaves the queue (delivered or
    /// withdrawn) back to the CPU: no chain runs, so the hardware does not
    /// read it.
    fn release(&mut self, frame: Self::Receipt) -> Self::Handle;

    /// Send `first` alone, as a single, from the logical queue `queue`.
    fn send_single(self, queue: L, first: &Self::Receipt) -> Self::OnAir;

    /// Send `first` and every frame of `rest`, in their order, as one
    /// aggregate PPDU from the logical queue `queue`.
    fn send_aggregate<'f>(
        self,
        queue: L,
        first: &'f Self::Receipt,
        rest: impl Iterator<Item = &'f Self::Receipt>,
    ) -> Self::OnAir
    where
        Self::Receipt: 'f;
}

/// A chain on the air.
pub trait OnAirChain: Sized {
    /// The ended chain.
    type Ended;
    /// The end, if the hardware reports it; the view back if not.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    fn ended(self) -> Result<Self::Ended, Self>;
}

/// What a settlement answers: the free queue, how many frames the chain
/// had and the logical queue it was sent from.
pub struct Settled<F, L> {
    /// The free queue's view.
    pub free: F,
    /// The chain's frames.
    pub count: usize,
    /// The logical queue the chain was sent from.
    pub queue: L,
}

/// The ended chain.
pub trait EndedChain<L>: Sized {
    /// The free queue.
    type Free;
    /// The chain detached under the hardware's proof: the free queue, the
    /// chain's count and its logical queue.
    ///
    /// # Errors
    ///
    /// The view back when the hardware held the chain, which it must not
    /// do: the port's indication raised, the air ended until the stop.
    fn settle(self) -> Result<Settled<Self::Free, L>, Self>;
}
