//! TRIAL (tasks/701, not for merge): one queue's chain through the port,
//! the queue's state the port's device's.
//!
//! The port holds the device; nothing above it holds a right of the queue.
//! The engine asks the port for the queue now ([`OneQueuePort::queue`]) and
//! is lent a view of its one state, which has only that state's
//! transitions. Each view is the port's own type (an associated type), so
//! the port lends the device's view with what its transitions need and the
//! contract adds no state of its own.

/// The queue now: one variant a state, each a view with its transitions.
pub enum QueueNow<F, A, E> {
    /// No chain: a send.
    Free(F),
    /// A chain on the air.
    OnAir(A),
    /// The chain ended: its settlement.
    Ended(E),
}

/// Where a frame lies in its body's bytes: its first byte and its length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameAt {
    /// The MPDU's first byte in the body.
    pub at: usize,
    /// The MPDU's bytes.
    pub length: usize,
}

/// A port of one transmit queue; `T` is what its caller keeps with a frame
/// on the air, given back with its body.
pub trait OneQueuePort<T: Copy> {
    /// A body of the network's memory, the CPU's.
    type Body;
    /// A frame laid out in its body, ready for a send.
    type Laid;
    /// Why a body's frame was not laid out.
    type Refused;
    /// The free queue's view.
    type Free<'p>: FreeQueue<T, Laid = Self::Laid, OnAir = Self::OnAir<'p>>
    where
        Self: 'p;
    /// The view of the queue with a chain on the air.
    type OnAir<'p>: OnAirQueue<Ended = Self::Ended<'p>>
    where
        Self: 'p;
    /// The view of the queue whose chain ended.
    type Ended<'p>: EndedQueue<T, Body = Self::Body>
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
    fn queue(&mut self) -> QueueNow<Self::Free<'_>, Self::OnAir<'_>, Self::Ended<'_>>;
}

/// The free queue's transition.
pub trait FreeQueue<T> {
    /// What a send takes.
    type Laid;
    /// The view after a send.
    type OnAir;
    /// Put `first` and the frames of `rest` on the air as one chain, as many
    /// as the port's chain holds; each frame's tag stays with it. What
    /// `rest` still holds stays the caller's.
    fn send<I: Iterator<Item = (Self::Laid, T)>>(
        self,
        first: (Self::Laid, T),
        rest: I,
    ) -> (Self::OnAir, I);
}

/// The transition of a queue with a chain on the air.
pub trait OnAirQueue: Sized {
    /// The view after the end.
    type Ended;
    /// The chain's end, if the hardware reports it.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    fn ended(self) -> Result<Self::Ended, Self>;
}

/// The transition of a queue whose chain ended.
pub trait EndedQueue<T> {
    /// The body that comes back.
    type Body;
    /// Every body of the chain back to `each`, with its tag, the queue free.
    /// When the hardware does not let the chain go, the port indicates it
    /// to the core that owns its life and gives nothing: the queue stays
    /// ended until the stop.
    fn settle(self, each: impl FnMut(Self::Body, T));
}
