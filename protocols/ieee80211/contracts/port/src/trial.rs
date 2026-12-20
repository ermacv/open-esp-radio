//! TRIAL (tasks/701, the form of 2026-12-20, "a frame is a thing in one
//! place"; not for merge): one transmit queue as the port gives it.
//!
//! The port's device holds the chain on the air and nothing else. A frame
//! waits in the engine's book with its record and its body; a publication
//! gives the device the frames by value, the first by type; a settlement
//! gives every body back by value, in the chain's order. Nothing above the
//! port holds a right of the queue: the queue's state is asked once, as a
//! view of the air.

/// Where a frame lies in its body: what the port's send writes the entry
/// from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameAt {
    /// The MPDU's first byte in the body.
    pub at: usize,
    /// The MPDU's bytes.
    pub length: usize,
}

/// The queue's air now: one view a state.
pub enum AirNow<F, A, E> {
    /// No chain on the air: a publication may go.
    Free(F),
    /// A chain on the air.
    OnAir(A),
    /// The chain ended: its settlement.
    Ended(E),
}

/// The air of the port `P` now, its views lent for `'p`.
pub type AirOf<'p, P> = AirNow<
    <P as OneQueuePort>::Free<'p>,
    <P as OneQueuePort>::OnAir<'p>,
    <P as OneQueuePort>::Ended<'p>,
>;

/// A port of one transmit queue.
pub trait OneQueuePort {
    /// A frame's body: its buffer.
    type Body;
    /// Access to a body's bytes, beside the air's view.
    type Access<'p>: BodyAccess<Self::Body>
    where
        Self: 'p;
    /// The free air.
    type Free<'p>: FreeAir<Body = Self::Body, OnAir = Self::OnAir<'p>>
    where
        Self: 'p;
    /// A chain on the air.
    type OnAir<'p>: OnAirChain<Ended = Self::Ended<'p>>
    where
        Self: 'p;
    /// The ended chain.
    type Ended<'p>: EndedChain<Body = Self::Body, Free = Self::Free<'p>>
    where
        Self: 'p;

    /// The bodies' access and the air now.
    fn queue(&mut self) -> (Self::Access<'_>, AirOf<'_, Self>);
}

/// What the engine writes in a body it holds.
pub trait BodyAccess<B> {
    /// Set the Retry bit of the frame in `body` (IEEE 802.11-2020
    /// 9.2.4.1.6).
    fn mark_retry(&self, body: &mut B);
}

/// The free air's transition.
pub trait FreeAir {
    /// A frame's body.
    type Body;
    /// The chain on the air.
    type OnAir;
    /// Publish `first` and every frame of `rest`, in their order, as one
    /// PPDU: each frame's entry written from its record, lent, linked; the
    /// queue started.
    fn send(
        self,
        first: (FrameAt, Self::Body),
        rest: impl Iterator<Item = (FrameAt, Self::Body)>,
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
pub trait EndedChain: Sized {
    /// A frame's body.
    type Body;
    /// The free air.
    type Free;
    /// Every body of the chain back to `each`, in the chain's order, under
    /// the hardware's proof; the air free.
    ///
    /// # Errors
    ///
    /// The view back when the hardware held the chain, which it must not
    /// do: nothing given, the port's indication raised, the air ended until
    /// the stop.
    fn settle(self, each: impl FnMut(Self::Body)) -> Result<Self::Free, Self>;
}
