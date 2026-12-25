//! The cable between the console and the network: frames in places of their own, each way
//! [`DEPTH`] of them, whose handles cross. A frame is written where its reader reads it.
//!
//! Each way has as many cells as places in both of its queues, so a handle that is sent or
//! comes home always finds one.
//!
//! A half of the cable ([`Half`]) crosses to the hart that has it, and is made a plug
//! there.

use core::task::{Context, Poll};

use oer_hil_services_ethernet::Frame;
use oer_portable_memory_hand_over::QueueNotify;

use crate::channel::{self, Channel, End, Notify};

/// Frames under way each way.
pub const DEPTH: usize = 4;

/// The handle of a frame's place: whoever has it reads or writes the frame there.
type Handle = &'static mut Frame;

/// The frames of one way: what is written goes there, and its place comes back.
struct Way {
    frames: [Frame; DEPTH],
    handles: Channel<Handle, Handle, DEPTH>,
}

impl Way {
    #[inline]
    const fn empty() -> Self {
        Self {
            frames: [Frame::EMPTY; DEPTH],
            handles: Channel::empty(),
        }
    }

    fn split(&'static mut self) -> (Written, Handles) {
        let (writing, reading) = self.handles.split();
        (
            Written {
                frames: self.frames.each_mut(),
                handles: writing,
            },
            reading,
        )
    }
}

/// A half of the handles of a way.
type Handles = channel::Half<Handle, Handle, DEPTH>;

/// The writer's half of a way, with every place.
struct Written {
    frames: [Handle; DEPTH],
    handles: Handles,
}

/// One end of the cable before its future has it.
#[must_use = "the other end waits for this one"]
pub struct Half {
    out: Written,
    came: Handles,
}

impl Half {
    /// The end, for a future of this executor.
    pub fn here(self) -> Plug<Notify, Notify> {
        let Self { out, came } = self;
        Plug {
            out: Writing {
                end: out.handles.here(),
                free: heapless::Vec::from_array(out.frames),
            },
            came: Reading {
                end: came.here(),
                came: heapless::Deque::new(),
            },
        }
    }
}

/// Both ways.
pub struct Cable {
    to_network: Way,
    to_console: Way,
}

/// One end of the cable: the frames it writes, and those it reads.
pub struct Plug<W: 'static, P: 'static> {
    pub out: Writing<W, P>,
    pub came: Reading<W, P>,
}

impl Cable {
    /// A cable with nothing under way. A static's initial value alone: inline, so that no
    /// copy of it is a function of the image.
    #[inline]
    pub const fn empty() -> Self {
        Self {
            to_network: Way::empty(),
            to_console: Way::empty(),
        }
    }

    /// The console's half, and the network's. The cable is lent for good, so there is one of
    /// each.
    pub fn split(&'static mut self) -> (Half, Half) {
        let (console_writes, network_reads) = self.to_network.split();
        let (network_writes, console_reads) = self.to_console.split();
        (
            Half {
                out: console_writes,
                came: console_reads,
            },
            Half {
                out: network_writes,
                came: network_reads,
            },
        )
    }
}

/// The writer's end of a way.
pub struct Writing<W: 'static, P: 'static> {
    end: End<Handle, Handle, DEPTH, W, P>,
    /// The places it has: the last one is written next.
    free: heapless::Vec<Handle, DEPTH>,
}

impl<W: QueueNotify, P: QueueNotify> Writing<W, P> {
    /// The place of the next frame, the same until it is sent; none while the reader has them
    /// all.
    pub fn vacant(&mut self) -> Option<&mut Frame> {
        if self.free.is_empty() {
            while let Some(home) = self.end.try_receive() {
                self.keep(home);
            }
        }
        self.free.last_mut().map(|place| &mut **place)
    }

    /// Send what is written in [`Self::next`].
    pub fn send(&mut self) {
        if let Some(place) = self.free.pop()
            && let Err(place) = self.end.try_send(place)
        {
            self.keep(place);
        }
    }

    /// There are no more places than this has room for.
    fn keep(&mut self, place: Handle) {
        let _kept = self.free.push(place);
    }

    /// Ready if [`Self::next`] has a place; if not, `cx` hears of one.
    pub fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.free.is_empty() {
            self.end.poll_receive_ready(cx)
        } else {
            Poll::Ready(())
        }
    }
}

/// The reader's end of a way.
pub struct Reading<W: 'static, P: 'static> {
    end: End<Handle, Handle, DEPTH, W, P>,
    /// The frames that came, the oldest first.
    came: heapless::Deque<Handle, DEPTH>,
}

impl<W: QueueNotify, P: QueueNotify> Reading<W, P> {
    /// The oldest frame that came, the same until it is done with.
    pub fn oldest(&mut self) -> Option<&Frame> {
        if self.came.is_empty() {
            while let Some(frame) = self.end.try_receive() {
                let _kept = self.came.push_back(frame);
            }
        }
        self.came.front().map(|frame| &**frame)
    }

    /// [`Self::oldest`] is read: its place goes home, empty.
    pub fn done(&mut self) {
        if let Some(place) = self.came.pop_front() {
            place.clear();
            let _home = self.end.try_send(place);
        }
    }

    /// Ready if a frame came; if not, `cx` hears of one.
    pub fn poll_oldest(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.came.is_empty() {
            self.end.poll_receive_ready(cx)
        } else {
            Poll::Ready(())
        }
    }
}

#[cfg(test)]
mod tests;
