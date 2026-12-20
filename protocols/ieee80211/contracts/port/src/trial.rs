//! TRIAL (tasks/701, the form of 1ed01683; not for merge): one transmit
//! queue as the port gives it.
//!
//! The port's device holds the chain on the air and nothing else. A frame
//! waits above the port with its record and its buffer's handle; a send
//! gives the device the frames by value, each with its record (a small
//! `Copy` value the engine chooses), the first by type; a settlement gives
//! every frame back by value with its record. The queue's state is asked
//! once, as a view of the air. A frame's buffer has its place among the
//! port's buffers ([`Placed`]), so what is kept of a frame above the port
//! is kept by that place.

use oer_portable_bounded::Index;

/// A frame's buffer and its place among the port's `N` buffers: two
/// frames held at once have two places, a buffer having one handle.
pub trait Placed<const N: usize> {
    /// The buffer's place.
    fn place(&self) -> Index<N>;
}

/// The queue's air now: one view a state.
pub enum AirNow<F, A, E> {
    /// No chain on the air: a send may go.
    Free(F),
    /// A chain on the air.
    OnAir(A),
    /// The chain ended: its settlement.
    Ended(E),
}

/// The air of the port `P` now, its views lent for `'p`.
pub type AirOf<'p, P, R> = AirNow<
    <P as OneQueuePort<R>>::Free<'p>,
    <P as OneQueuePort<R>>::OnAir<'p>,
    <P as OneQueuePort<R>>::Ended<'p>,
>;

/// A port of one transmit queue whose frames carry the record `R`.
pub trait OneQueuePort<R: Copy> {
    /// A frame's buffer, laid out: its handle.
    type Frame;
    /// What the engine may write in a frame it holds, beside the air's
    /// view.
    type Access<'p>: FrameAccess<Self::Frame>
    where
        Self: 'p;
    /// The free air.
    type Free<'p>: FreeAir<R, Frame = Self::Frame, OnAir = Self::OnAir<'p>>
    where
        Self: 'p;
    /// A chain on the air.
    type OnAir<'p>: OnAirChain<Ended = Self::Ended<'p>>
    where
        Self: 'p;
    /// The ended chain.
    type Ended<'p>: EndedChain<R, Frame = Self::Frame, Free = Self::Free<'p>>
    where
        Self: 'p;

    /// The frames' access and the air now.
    fn queue(&mut self) -> (Self::Access<'_>, AirOf<'_, Self, R>);
}

/// What the engine writes in a frame it holds.
pub trait FrameAccess<H> {
    /// Ready a frame the hardware sent for another send: its Retry bit set
    /// (IEEE 802.11-2020 9.2.4.1.6), its descriptor given back to the
    /// hardware.
    fn mark_retry(&self, frame: &mut H);
}

/// The free air's transitions.
pub trait FreeAir<R> {
    /// A frame's buffer.
    type Frame;
    /// The chain on the air.
    type OnAir;
    /// Send `first` alone, as a single.
    fn send_single(self, first: (Self::Frame, R)) -> Self::OnAir;
    /// Send `first` and every frame of `rest`, in their order, as one
    /// aggregate PPDU.
    fn send_aggregate(
        self,
        first: (Self::Frame, R),
        rest: impl Iterator<Item = (Self::Frame, R)>,
    ) -> Self::OnAir;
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

/// The ended chain.
pub trait EndedChain<R>: Sized {
    /// A frame's buffer.
    type Frame;
    /// The free air.
    type Free;
    /// Every frame of the chain back to `each` with its record, in an
    /// order of the port's, under the hardware's proof; the air free.
    ///
    /// # Errors
    ///
    /// The view back when the hardware held the chain, which it must not
    /// do: nothing given, every record kept with its frame, the port's
    /// indication raised, the air ended until the stop.
    fn settle(self, each: impl FnMut(Self::Frame, R)) -> Result<Self::Free, Self>;
}
