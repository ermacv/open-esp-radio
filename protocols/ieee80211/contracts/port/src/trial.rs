//! TRIAL (tasks/701, not for merge): one queue's frame through the port, the
//! queue's state the port's device's.
//!
//! The port holds the device; nothing above it holds a right of the queue.
//! The engine asks the port for the queue now ([`OneQueuePort::queue`]) and
//! is lent a view of its one state, which has only that state's
//! transitions. Each view is the port's own type (an associated type), so
//! the port lends the device's view with what its transitions need and the
//! contract adds no state of its own.

/// The queue now: one variant a state, each a view with its transitions.
pub enum QueueNow<F, A, E> {
    /// No frame: a send.
    Free(F),
    /// A frame on the air.
    OnAir(A),
    /// The frame ended: its settlement.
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
/// on the air, given back at its settlement.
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
    /// The view of the queue with a frame on the air.
    type OnAir<'p>: OnAirQueue<T, Ended = Self::Ended<'p>>
    where
        Self: 'p;
    /// The view of the queue whose frame ended.
    type Ended<'p>: EndedQueue<T, Free = Self::Free<'p>, Body = Self::Body>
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
    /// Put `laid` on the air; `tag` stays with it.
    fn send(self, laid: Self::Laid, tag: T) -> Self::OnAir;
}

/// The transition of a queue with a frame on the air.
pub trait OnAirQueue<T>: Sized {
    /// The view after the end.
    type Ended;
    /// The frame's tag.
    fn tag(&self) -> T;
    /// The frame's end, if the hardware reports it.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    fn ended(self) -> Result<Self::Ended, Self>;
}

/// The transition of a queue whose frame ended.
pub trait EndedQueue<T> {
    /// The free queue's view.
    type Free;
    /// The body that comes back.
    type Body;
    /// The frame's tag.
    fn tag(&self) -> T;
    /// The frame settled.
    fn settle(self) -> Settled<Self::Free, Self::Body, T>;
}

/// What a settlement gave.
pub enum Settled<F, B, T> {
    /// The queue free, the body the CPU's again, the frame's tag.
    Home {
        /// The queue, free.
        free: F,
        /// The body.
        body: B,
        /// The frame's tag.
        tag: T,
    },
    /// The hardware did not let the frame go: the port raised its
    /// indication and this queue gives nothing until the stop.
    Held,
}
