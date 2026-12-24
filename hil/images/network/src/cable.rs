//! The cable between the console and the network: frames in places of their own, each way
//! [`DEPTH`] of them, whose handles cross. A frame is written where its reader reads it.
//!
//! Each way has as many cells as places in both of its queues, so a handle that is sent or
//! comes home always finds one.

use core::task::{Context, Poll};

use oer_hil_services_ethernet::Frame;
use oer_portable_memory_hand_over::QueueNotify;

use crate::channel::{Channel, End, Notify};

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
    const fn new() -> Self {
        Self {
            frames: [Frame::EMPTY; DEPTH],
            handles: Channel::new(),
        }
    }

    fn split(&'static mut self) -> (Writing<Notify, Notify>, Reading<Notify, Notify>) {
        let (writing, reading) = self.handles.split();
        (
            Writing {
                end: writing,
                free: heapless::Vec::from_array(self.frames.each_mut()),
            },
            Reading {
                end: reading,
                came: heapless::Deque::new(),
            },
        )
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
    pub const fn new() -> Self {
        Self {
            to_network: Way::new(),
            to_console: Way::new(),
        }
    }

    /// The console's end, and the network's. The cable is lent for good, so there is one of
    /// each.
    pub fn split(&'static mut self) -> (Plug<Notify, Notify>, Plug<Notify, Notify>) {
        let (console_writes, network_reads) = self.to_network.split();
        let (network_writes, console_reads) = self.to_console.split();
        (
            Plug {
                out: console_writes,
                came: console_reads,
            },
            Plug {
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
    pub fn next(&mut self) -> Option<&mut Frame> {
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
