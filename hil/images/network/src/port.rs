//! The network's port: its end of the cable to the console.

use core::task::{Context, Poll};

use oer::network::EthernetHeader;
use oer::network::ethernet::{
    Answer, CopyReason, EthernetFrameView, FramePort, FrameSource, Holding, Keep, Lent,
    LinkSnapshot, LinkState, More, NeverHeld, PortWakes, Slot, Taken,
};
use oer_portable_memory_hand_over::QueueNotify;

use crate::cable::Plug;

/// The network's end of the cable, as its port. `W` tells it, and `P` the console.
pub struct HostPort<W: 'static, P: 'static> {
    plug: Plug<W, P>,
    raised: Raised,
}

/// Whether the network said that something waits, since a place was lent last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Raised {
    Nothing,
    Something,
}

impl<W, P> HostPort<W, P> {
    pub const fn new(plug: Plug<W, P>) -> Self {
        Self {
            plug,
            raised: Raised::Nothing,
        }
    }
}

impl<W: QueueNotify, P: QueueNotify> FramePort for HostPort<W, P> {
    fn raise(&mut self) {
        self.raised = Raised::Something;
    }

    fn lend(&mut self, write: impl FnOnce(&mut Slot<'_>) -> Answer) -> Lent {
        if self.raised == Raised::Nothing {
            return Lent::None;
        }
        let Some(frame) = self.plug.out.vacant() else {
            return Lent::None;
        };
        self.raised = Raised::Nothing;
        // The place of one that is not sent is the next frame's.
        if let Answer::Written {
            frame: written,
            more,
        } = write(&mut Slot::new(frame.room(), None))
        {
            frame.holds(written.octets());
            self.plug.out.send();
            if more == More::Yes {
                self.raised = Raised::Something;
            }
        }
        Lent::One
    }
}

impl<W: QueueNotify, P: QueueNotify> PortWakes for HostPort<W, P> {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let received = self.plug.came.poll_oldest(cx).is_ready();
        let room = self.raised == Raised::Something && self.plug.out.poll_next(cx).is_ready();
        if received || room {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl<W: QueueNotify, P: QueueNotify> FrameSource for HostPort<W, P> {
    type Held = NeverHeld;

    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<NeverHeld> {
        let Some(frame) = self.plug.came.oldest() else {
            return Taken::Empty;
        };
        // One cut within its header is nobody's.
        if let Ok((header, payload)) = EthernetHeader::parse(frame.octets()) {
            let view = EthernetFrameView {
                destination: header.destination,
                source: header.source,
                ether_type: header.ether_type,
                payload,
            };
            // The port lends no place, whatever its reader answers.
            read(view, Holding::Copied(CopyReason::Format));
        }
        self.plug.came.done();
        Taken::Read
    }

    fn link(&self) -> LinkSnapshot {
        LinkSnapshot {
            state: LinkState::Up,
            epoch: 1,
        }
    }
}

#[cfg(test)]
mod tests;
