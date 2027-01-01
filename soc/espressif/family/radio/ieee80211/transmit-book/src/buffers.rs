//! The buffers and their lists.
//!
//! A buffer is the only record of what it is, and what it is says which list it is on: a free one is on the free
//! list, one with a frame on its queue's, and one that is out on none. One function writes a buffer and its list
//! ([`Buffers::becomes`]). A list holds numbers, and a buffer on one names the next.

use core::num::NonZeroU8;

use oer_portable_values_bounded::{Index, IndexOctet, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{Seal, TxQueue, TxQueuePlace, TxQueueSet};

/// What lies behind a buffer on its list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next<const N: usize> {
    Nothing,
    Buffer(IndexOctet<N>),
}

/// A list over the buffers: its first and last buffers and its length, an
/// octet each. An empty one is zeros.
#[derive(Clone, Copy)]
enum List<const N: usize> {
    Empty,
    Of {
        first: IndexOctet<N>,
        last: IndexOctet<N>,
        length: NonZeroU8,
    },
}

impl<const N: usize> List<N> {
    /// How many buffers it has.
    #[optimize(speed)] const fn length(self) -> Length<N> {
        match self {
            Self::Empty => Length::ZERO,
            Self::Of { length, .. } => Length::clamped(length.get() as usize),
        }
    }

    #[optimize(speed)] const fn first(self) -> Option<IndexOctet<N>> {
        match self {
            Self::Empty => None,
            Self::Of { first, .. } => Some(first),
        }
    }

    #[optimize(speed)] const fn last(self) -> Option<IndexOctet<N>> {
        match self {
            Self::Empty => None,
            Self::Of { last, .. } => Some(last),
        }
    }

    /// With `place` behind its last.
    #[optimize(speed)] const fn with(self, place: IndexOctet<N>) -> Self {
        match self {
            Self::Empty => Self::Of {
                first: place,
                last: place,
                length: NonZeroU8::MIN,
            },
            Self::Of { first, length, .. } => Self::Of {
                first,
                last: place,
                length: length.saturating_add(1),
            },
        }
    }

    /// Without `place`, between `before` and `next`.
    #[optimize(speed)] fn without(self, place: IndexOctet<N>, before: Option<IndexOctet<N>>, next: Next<N>) -> Self {
        let Self::Of {
            first,
            last,
            length,
        } = self
        else {
            return Self::Empty;
        };
        let Some(length) = NonZeroU8::new(length.get().wrapping_sub(1)) else {
            return Self::Empty;
        };
        Self::Of {
            first: match (before, next) {
                (None, Next::Buffer(next)) => next,
                (None, Next::Nothing) | (Some(_), _) => first,
            },
            last: match before {
                Some(before) if last == place => before,
                Some(_) | None => last,
            },
            length,
        }
    }
}

/// The free buffers, of which the one that was freed last goes out first.
#[derive(Clone, Copy)]
struct Free<const N: usize> {
    first: Next<N>,
    count: Length<N>,
}

/// A frame that lies in its buffer: what a queue's list holds, whole.
pub(crate) struct Lies<R, M, L> {
    /// The buffer's memory.
    pub(crate) memory: M,
    /// What the device answered of the lay, given with the frame to each chain it goes in: carried
    /// and never read here.
    pub(crate) laid: L,
    /// What it was laid with: every frame of a chain has the same.
    pub(crate) seal: Seal,
    /// The engine's record, carried and never read here.
    pub(crate) record: R,
}

/// A frame on its queue's list.
pub(crate) struct Lying<F, const N: usize> {
    pub(crate) frame: F,
    /// The buffer of the one behind it.
    pub(crate) behind: Option<Index<N>>,
}

/// What a buffer is: its memory `M` lies here while it is free or has a frame, and is somebody's
/// while it is out, for one of the engine's queues `Q` or for none.
// Its own tag and no gap in `M`'s values: the first variant is zero whatever `M` is.
#[repr(u8)]
enum Buffer<Q, R, M, L, const N: usize> {
    /// Out, for nobody: free as it comes back. The first, so that new buffers are zeros.
    Disowned,
    /// Free, on the free list.
    Free(Next<N>, M),
    /// Laid, or in a chain, on its queue's list.
    Lies(Next<N>, Lies<R, M, L>),
    /// Out, for this queue's next frame.
    Lent(Q),
    /// Out, for a frame that somebody encodes whole, of no queue yet.
    Block,
}

impl<Q, R, M, L, const N: usize> Buffer<Q, R, M, L, N> {
    /// Whether it is out for a queue's frame, the disowned among them.
    #[optimize(speed)] const fn is_lent(&self) -> bool {
        matches!(self, Self::Lent(_) | Self::Disowned)
    }
}

/// Whom a buffer that is taken is for.
#[derive(Clone, Copy)]
pub(crate) enum Out<Q> {
    /// This queue's next frame.
    For(Q),
    /// A frame that somebody encodes whole.
    Encoded,
}

/// Where a buffer leaves from ([`Buffers::becomes`]).
#[derive(Clone, Copy)]
enum From<Q, const N: usize> {
    /// It is out.
    Out,
    /// The free list, whose first it is.
    Free,
    /// This queue's list, where it lies behind that one, or is the first.
    Queue(Q, Option<Index<N>>),
}

/// Where a buffer goes.
#[derive(Clone, Copy)]
enum To<Q, W> {
    /// It is the first free one.
    Free,
    Out(Out<W>),
    /// It is the last of this queue.
    Queue(Q),
}

/// One of the engine's queues: its frames, and how many buffers are lent for it.
#[derive(Clone, Copy)]
struct Line<const N: usize> {
    list: List<N>,
    lent: u8,
}

impl<const N: usize> Line<N> {
    const EMPTY: Self = Self {
        list: List::Empty,
        lent: 0,
    };

    /// Whether it has neither a frame nor a buffer lent.
    #[optimize(speed)] const fn is_empty(self) -> bool {
        matches!(self.list, List::Empty) && self.lent == 0
    }

    /// How many buffers are lent for it.
    #[optimize(speed)] const fn lent(self) -> Length<N> {
        Length::clamped(self.lent as usize)
    }
}

/// `N` buffers and the lists that they are on: one for each of `QUEUES` queues `Q` of the engine, and the free one.
pub(crate) struct Buffers<Q: TxQueue, R, M, L, const N: usize, const QUEUES: usize> {
    /// What each buffer is, with the frame that lies in it.
    buffers: [Buffer<Q::Lent, R, M, L, N>; N],
    /// Each queue's list and its buffers lent.
    queues: [Line<N>; QUEUES],
    /// The queues whose line is not empty: changed with the line, by [`Self::line`] alone.
    held: Q::Set,
    /// The buffers no queue holds.
    free: Free<N>,
    /// How many are not out for the network ([`Self::rooms_out`]): the free, those with a frame and the blocks. None in
    /// new ones, so that they are zeros.
    ///
    /// Each buffer says it of itself. It is kept because the engine asks it at each of its rounds while the network
    /// waits for room, which beside a stream is all the while, and a walk over the buffers is long.
    /// [`Self::becomes`] alone writes it, with the buffer.
    home: Length<N>,
}

impl<Q: TxQueue, R, M, L, const N: usize, const QUEUES: usize> Buffers<Q, R, M, L, N, QUEUES> {
    /// Every buffer out, for nobody. It is zeros.
    pub(crate) const EMPTY: Self = Self {
        buffers: [const { Buffer::Disowned }; N],
        queues: [Line::EMPTY; QUEUES],
        held: Q::Set::EMPTY,
        free: Free {
            first: Next::Nothing,
            count: Length::ZERO,
        },
        home: Length::ZERO,
    };

    /// The memory of the buffer at `at`, to be read as it lies; `None` while it is
    /// lent.
    pub(crate) fn memory(&self, at: Index<N>) -> Option<&M> {
        match at.entry(&self.buffers) {
            Buffer::Free(_, memory) | Buffer::Lies(_, Lies { memory, .. }) => Some(memory),
            Buffer::Lent(_) | Buffer::Disowned | Buffer::Block => None,
        }
    }

    /// The buffers lent for a queue's frames and not come back, the disowned among them.
    #[optimize(speed)] pub(crate) fn rooms_out(&self) -> Length<N> {
        Length::clamped(N.saturating_sub(self.home.get()))
    }

    #[optimize(speed)] pub(crate) const fn free(&self) -> Length<N> {
        self.free.count
    }

    /// The queues that have a frame or a buffer lent.
    #[optimize(speed)] pub(crate) const fn held(&self) -> &Q::Set {
        &self.held
    }
}

impl<Q: TxQueuePlace<QUEUES>, R, M, L, const N: usize, const QUEUES: usize>
    Buffers<Q, R, M, L, N, QUEUES>
{
    /// How many frames `queue` has, and how many buffers are lent for it.
    #[optimize(speed)] pub(crate) fn counts(&self, queue: Q) -> (Length<N>, Length<N>) {
        let line = queue.place().read(&self.queues);
        (line.list.length(), line.lent())
    }

    /// The first frame of `queue`.
    #[optimize(speed)] pub(crate) fn first(&self, queue: Q) -> Option<Index<N>> {
        let line = queue.place().entry(&self.queues);
        Some(line.list.first()?.at())
    }

    /// The frame in the buffer at `at`, and the one behind it in its queue. `None`: none lies there.
    ///
    /// **It is asked of a buffer that a queue's list or a chain names**, and there one lies: [`Self::becomes`] alone
    /// writes a buffer, and puts it on the list of what it is.
    #[optimize(speed)] pub(crate) fn frame(&self, at: Index<N>) -> Option<Lying<&Lies<R, M, L>, N>> {
        match at.entry(&self.buffers) {
            Buffer::Lies(next, lies) => Some(Lying {
                frame: lies,
                behind: behind(*next),
            }),
            Buffer::Free(..) | Buffer::Lent(_) | Buffer::Disowned | Buffer::Block => None,
        }
    }

    /// The same, to be written.
    #[optimize(speed)] pub(crate) fn frame_mut(&mut self, at: Index<N>) -> Option<Lying<&mut Lies<R, M, L>, N>> {
        match at.slot(&mut self.buffers) {
            Buffer::Lies(next, lies) => Some(Lying {
                frame: lies,
                behind: behind(*next),
            }),
            Buffer::Free(..) | Buffer::Lent(_) | Buffer::Disowned | Buffer::Block => None,
        }
    }

    /// The frames of `queue`, oldest first.
    #[optimize(speed)] pub(crate) fn frames(&self, queue: Q) -> impl Iterator<Item = (Index<N>, &Lies<R, M, L>)> + '_ {
        let mut next = self.first(queue);
        core::iter::from_fn(move || {
            let at = next?;
            let Lying { frame, behind } = self.frame(at)?;
            next = behind;
            Some((at, frame))
        })
    }

    /// The first free buffer goes out, for `whom`: its memory and its place. `None`: none is free.
    #[optimize(speed)] pub(crate) fn take(&mut self, whom: Out<Q::Lent>) -> Option<(M, IndexOctet<N>)> {
        let Next::Buffer(place) = self.free.first else {
            return None;
        };
        let memory = self.becomes(
            place.at(),
            From::Free,
            To::Out(whom),
            |buffer, _, memory| {
                *buffer = out(whom);
                memory
            },
        )?;
        Some((memory, place))
    }

    /// The buffer at `at`, which was out, has its `memory` and is free.
    pub(crate) fn give(&mut self, at: Index<N>, memory: M) {
        self.becomes(at, From::Out, To::Free, |buffer, next, _| {
            *buffer = Buffer::Free(next, memory);
        });
    }

    /// The buffer at `at` is out, for a frame that somebody encodes whole.
    pub(crate) fn block(&mut self, at: Index<N>) {
        let whom = Out::Encoded;
        self.becomes(at, From::Out, To::Out(whom), |buffer, _, _| {
            *buffer = out(whom);
        });
    }

    /// The buffer at `at`, which was out, has a frame, the last of `queue`: of this `memory` and `record`, laid so.
    ///
    /// Within its callers the record is written once, from the engine's answer to its place. Called, it is moved there
    /// twice more.
    #[inline(always)]
    #[optimize(speed)] pub(crate) fn lies(
        &mut self,
        queue: Q,
        at: Index<N>,
        memory: M,
        (laid, seal): (L, Seal),
        record: R,
    ) {
        self.becomes(at, From::Out, To::Queue(queue), |buffer, next, _| {
            *buffer = Buffer::Lies(
                next,
                Lies {
                    memory,
                    laid,
                    seal,
                    record,
                },
            );
        });
    }

    /// The frame in the buffer at `at`, which is of `queue`, behind the one at `before`, leaves it,
    /// and the buffer is free.
    #[optimize(speed)] pub(crate) fn leaves(&mut self, queue: Q, before: Option<Index<N>>, at: Index<N>) {
        let from = From::Queue(queue, before);
        self.becomes(at, from, To::Free, |buffer, next, memory| {
            // What was on a list has its memory.
            if let Some(memory) = memory {
                *buffer = Buffer::Free(next, memory);
            }
        });
    }

    /// The buffer at `at` came back: the queue it was lent for, which has one fewer
    /// out; `None` when nobody owned it.
    #[optimize(speed)] pub(crate) fn came_back(&mut self, at: Index<N>) -> Option<Q::Lent> {
        let Buffer::Lent(queue) = *at.entry(&self.buffers) else {
            return None;
        };
        self.line(queue.into(), |line| {
            line.lent = line.lent().decrement().to_u8()
        });
        Some(queue)
    }

    /// The buffers that are out for `queue` are nobody's.
    pub(crate) fn disown(&mut self, queue: Q::Lent) {
        self.line(queue.into(), |line| line.lent = 0);
        for buffer in &mut self.buffers {
            if matches!(buffer, Buffer::Lent(of) if *of == queue) {
                *buffer = Buffer::Disowned;
            }
        }
    }

    /// The buffer at `at` goes off the list that it leaves `from`, is written by `write`, and is on the one that it goes `to`.
    /// `write` is given the buffer, what lies behind it there, and the memory that lay in it. Nothing else puts a
    /// buffer on a list or takes one off, or says how many are out.
    ///
    /// Each of its callers names both, and has the rest of it left out.
    #[inline(always)]
    #[optimize(speed)] fn becomes<T>(
        &mut self,
        at: Index<N>,
        from: From<Q, N>,
        to: To<Q, Q::Lent>,
        write: impl FnOnce(&mut Buffer<Q::Lent, R, M, L, N>, Next<N>, Option<M>) -> T,
    ) -> T {
        let place = IndexOctet::of(at);
        // One that is out has no link and no memory. A frame's memory goes on, and no frame is moved.
        let (next, memory) = match from {
            From::Out => (Next::Nothing, None),
            From::Free | From::Queue(..) => {
                match core::mem::replace(at.slot(&mut self.buffers), Buffer::Disowned) {
                    Buffer::Free(next, memory) | Buffer::Lies(next, Lies { memory, .. }) => {
                        (next, Some(memory))
                    }
                    Buffer::Lent(_) | Buffer::Disowned | Buffer::Block => (Next::Nothing, None),
                }
            }
        };
        match from {
            // A block is out for somebody who encodes, and was counted as it went.
            From::Out if at.entry(&self.buffers).is_lent() => self.home = self.home.increment(),
            From::Out => {}
            From::Free => {
                self.free = Free {
                    first: next,
                    count: self.free.count.decrement(),
                };
            }
            From::Queue(queue, before) => {
                if let Some(before) = before {
                    self.link(before, next);
                }
                let before = before.map(IndexOctet::of);
                self.line(queue, |line| {
                    line.list = line.list.without(place, before, next)
                });
            }
        }
        let behind = match to {
            To::Out(Out::Encoded) => Next::Nothing,
            To::Out(Out::For(queue)) => {
                self.line(queue.into(), |line| {
                    line.lent = line.lent().increment().to_u8()
                });
                self.home = self.home.decrement();
                Next::Nothing
            }
            To::Free => {
                let behind = self.free.first;
                self.free = Free {
                    first: Next::Buffer(place),
                    count: self.free.count.increment(),
                };
                behind
            }
            To::Queue(queue) => {
                let last = self.line(queue, |line| {
                    let last = line.list.last();
                    line.list = line.list.with(place);
                    last
                });
                if let Some(last) = last {
                    self.link(last.at(), Next::Buffer(place));
                }
                Next::Nothing
            }
        };
        write(at.slot(&mut self.buffers), behind, memory)
    }

    /// `next` lies behind the frame at `at`, which is on a queue's list.
    #[optimize(speed)] fn link(&mut self, at: Index<N>, next: Next<N>) {
        // A queue's list names buffers with a frame alone: `Self::becomes` alone writes both.
        if let Buffer::Lies(link, _) = at.slot(&mut self.buffers) {
            *link = next;
        }
    }

    /// Change the line of `queue`: whether it holds anything is said anew.
    #[optimize(speed)] fn line<T>(&mut self, queue: Q, change: impl FnOnce(&mut Line<N>) -> T) -> T {
        let line = queue.place().slot(&mut self.queues);
        let done = change(line);
        if line.is_empty() {
            self.held.remove(queue);
        } else {
            self.held.insert(queue);
        }
        done
    }
}

/// A buffer that is out for `whom`.
const fn out<Q: Copy, R, M, L, const N: usize>(whom: Out<Q>) -> Buffer<Q, R, M, L, N> {
    match whom {
        Out::For(queue) => Buffer::Lent(queue),
        Out::Encoded => Buffer::Block,
    }
}

/// The buffer that `next` names.
fn behind<const N: usize>(next: Next<N>) -> Option<Index<N>> {
    match next {
        Next::Nothing => None,
        Next::Buffer(place) => Some(place.at()),
    }
}

#[cfg(test)]
impl<Q, R, M, L, const N: usize, const QUEUES: usize> Buffers<Q, R, M, L, N, QUEUES>
where
    Q: TxQueuePlace<QUEUES>,
    Q::Set: core::fmt::Debug,
{
    /// Each buffer is on the list of what it is, once, or out; each queue's list ends at its last; each queue says how many are out
    /// for it; and the set has the queues that hold something. How many frames each queue of `queues` has.
    pub(crate) fn check(&self, queues: impl Iterator<Item = Q>) -> [usize; QUEUES] {
        let mut seen = [0_u8; N];
        let mut walk = |mut next: Next<N>, frees: bool| {
            let (mut count, mut last) = (0, None);
            while let Next::Buffer(place) = next {
                next = match (place.at().entry(&self.buffers), frees) {
                    (Buffer::Free(next, _), true) | (Buffer::Lies(next, _), false) => *next,
                    _ => panic!("a list names a buffer that is something else"),
                };
                let seen = place.at().slot(&mut seen);
                assert_eq!(*seen, 0, "it is on one list, once");
                *seen = 1;
                (count, last) = (count + 1, Some(place));
            }
            (count, last)
        };
        let lengths = self.queues.map(|line| {
            let (first, end) = match line.list {
                List::Empty => (Next::Nothing, None),
                List::Of { first, last, .. } => (Next::Buffer(first), Some(last)),
            };
            let (count, last) = walk(first, false);
            assert_eq!((count, last), (line.list.length().get(), end));
            count
        });
        assert_eq!(walk(self.free.first, true).0, self.free.count.get());
        let mut out = [0; QUEUES];
        for (seen, buffer) in seen.iter().zip(&self.buffers) {
            let on_one = matches!(buffer, Buffer::Free(..) | Buffer::Lies(..));
            assert_eq!(*seen == 1, on_one, "it is on the list of what it is");
            if let Buffer::Lent(queue) = buffer {
                *Into::<Q>::into(*queue).place().slot(&mut out) += 1;
            }
        }
        assert_eq!(self.queues.map(|line| line.lent), out, "each queue's lent");
        let lent = self.buffers.iter().filter(|buffer| buffer.is_lent());
        assert_eq!(self.rooms_out().get(), lent.count(), "how many are out");
        let holds = queues.fold(Q::Set::EMPTY, |mut holds, queue| {
            let place = queue.place();
            if place.read(&lengths) != 0 || place.read(&out) != 0 {
                holds.insert(queue);
            }
            holds
        });
        assert_eq!(self.held, holds, "the queues that hold something");
        lengths
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    /// A buffer costs its frame, which its memory, its record and what its lay answered are of, and a word that says what
    /// it is and what lies behind it; a queue of the engine's four octets: 544 for an access point of sixteen clients
    /// and its group, of eight TIDs each.
    #[test]
    fn a_queue_costs_four_octets_and_a_buffer_a_word_beside_its_frame() {
        type Octets = &'static mut [u8; 8];
        assert_eq!(size_of::<IndexOctet<32>>(), 1);
        assert_eq!(size_of::<[Line<32>; 17 * 8]>(), 544);
        assert_eq!(
            size_of::<Buffer<[u8; 2], [u32; 8], Octets, u32, 32>>(),
            size_of::<Lies<[u32; 8], Octets, u32>>() + size_of::<usize>(),
        );
    }
}
