//! TRIAL (tasks/701, the third trial, not for merge): one queue's chains
//! through the port, the queue's state the port's device's.
//!
//! The port holds the device; nothing above it holds a right of the queue.
//! The engine asks the port for the queue now ([`OneQueuePort::queue`]) and
//! is lent a view of each of the queue's two independent facts, its air and
//! its next chain, with the port's tools their transitions use. A frame is
//! named by its position in its chain, as the engine's book names it: the
//! port keeps nothing of the engine's with a frame.

use oer_portable_bounded::Index;

/// The positions a chain may hold: the frames of a
/// [`FrameSet`](crate::data::FrameSet).
pub const CHAIN: usize = 64;

/// A frame's position in its chain, the first at zero.
pub type Position = Index<CHAIN>;

/// Where a frame lies in its body's bytes: its first byte and its length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameAt {
    /// The MPDU's first byte in the body.
    pub at: usize,
    /// The MPDU's bytes.
    pub length: usize,
}

/// What a settlement does with a frame of the ended chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameEnd {
    /// Its body comes back.
    Released,
    /// It stays the port's, first of the next chain, in its order.
    Kept,
}

/// The queue's air now.
pub enum AirNow<F, A, E> {
    /// No chain on the air: a send.
    Free(F),
    /// A chain on the air.
    OnAir(A),
    /// The chain ended: its settlement.
    Ended(E),
}

/// The queue's next chain now.
pub enum NextNow<E, R> {
    /// None: a chain may be prepared.
    Empty(E),
    /// One prepared.
    Ready(R),
}

/// The queue now: the port's tools and a view of each fact.
pub struct QueueNow<T, F, A, E, M, R> {
    /// What the transitions use.
    pub tools: T,
    /// The air.
    pub air: AirNow<F, A, E>,
    /// The next chain.
    pub next: NextNow<M, R>,
}

/// A settlement's result.
pub enum Settled<F, E, N> {
    /// The air free; the next chain, the kept frames first.
    Free(F, N),
    /// The hardware held the chain, which it must not do: nothing came
    /// back, the port indicated it to the core that owns its life, and the
    /// air stays ended until the stop.
    Held(E, N),
}

/// The queue now of the port `P`, its views lent for `'p`.
pub type QueueOf<'p, P> = QueueNow<
    <P as OneQueuePort>::Tools<'p>,
    <P as OneQueuePort>::Free<'p>,
    <P as OneQueuePort>::OnAir<'p>,
    <P as OneQueuePort>::Ended<'p>,
    <P as OneQueuePort>::Empty<'p>,
    <P as OneQueuePort>::Ready<'p>,
>;

/// A port of one transmit queue.
pub trait OneQueuePort {
    /// A body of the network's memory, the CPU's.
    type Body;
    /// A frame laid out in its body, ready for a chain.
    type Laid;
    /// Why a body's frame was not laid out.
    type Refused;
    /// What the views' transitions use, lent by the port.
    type Tools<'p>
    where
        Self: 'p;
    /// The free air's view.
    type Free<'p>: FreeAir<
            Self::Tools<'p>,
            Ready = Self::Ready<'p>,
            OnAir = Self::OnAir<'p>,
            Empty = Self::Empty<'p>,
        >
    where
        Self: 'p;
    /// The view of a chain on the air.
    type OnAir<'p>: OnAirChain<Self::Tools<'p>, Ended = Self::Ended<'p>>
    where
        Self: 'p;
    /// The view of the ended chain.
    type Ended<'p>: EndedChain<
            Self::Tools<'p>,
            Body = Self::Body,
            Free = Self::Free<'p>,
            Empty = Self::Empty<'p>,
            Ready = Self::Ready<'p>,
        >
    where
        Self: 'p;
    /// The view of no next chain.
    type Empty<'p>: EmptyNext<Self::Tools<'p>, Laid = Self::Laid, Ready = Self::Ready<'p>>
    where
        Self: 'p;
    /// The view of the prepared next chain.
    type Ready<'p>
    where
        Self: 'p;

    /// Lay the frame `frame` out in `body`.
    ///
    /// # Errors
    ///
    /// The refusal with the body: the frame's geometry does not fit the
    /// port's buffer (the network's input).
    fn lay(
        &mut self,
        body: Self::Body,
        frame: FrameAt,
    ) -> Result<Self::Laid, (Self::Refused, Self::Body)>;

    /// The queue now.
    fn queue(&mut self) -> QueueOf<'_, Self>;
}

/// The transition of no next chain.
pub trait EmptyNext<T> {
    /// What a chain takes.
    type Laid;
    /// The view after it.
    type Ready;
    /// Prepare `first` and every frame of `rest` as the next chain, in
    /// their order, from position zero.
    fn prepare(
        self,
        tools: &mut T,
        first: Self::Laid,
        rest: impl Iterator<Item = Self::Laid>,
    ) -> Self::Ready;
}

/// The free air's transition.
pub trait FreeAir<T> {
    /// The prepared chain's view.
    type Ready;
    /// The view after a send.
    type OnAir;
    /// The next chain's view after a send.
    type Empty;
    /// Put the prepared chain on the air.
    fn send(self, next: Self::Ready, tools: &mut T) -> (Self::OnAir, Self::Empty);
}

/// The transition of a chain on the air.
pub trait OnAirChain<T>: Sized {
    /// The view after the end.
    type Ended;
    /// The chain's end, if the hardware reports it.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    fn ended(self, tools: &mut T) -> Result<Self::Ended, Self>;
}

/// The transition of an ended chain.
pub trait EndedChain<T>: Sized {
    /// The body that comes back.
    type Body;
    /// The free air's view.
    type Free;
    /// The view of no next chain.
    type Empty;
    /// The view of the prepared next chain.
    type Ready;
    /// Walk the chain once, in its order: each frame `decide` releases back
    /// to `each` with its position; those it keeps become the next chain's
    /// first frames, in their order, before a prepared chain.
    fn settle(
        self,
        next: NextNow<Self::Empty, Self::Ready>,
        tools: &mut T,
        decide: impl FnMut(Position) -> FrameEnd,
        each: impl FnMut(Self::Body, Position),
    ) -> Settled<Self::Free, Self, NextNow<Self::Empty, Self::Ready>>;
}
