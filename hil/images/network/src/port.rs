//! The network's port: its end of the cable to the console.

use core::task::{Context, Poll};

use oer::network::ethernet::{
    Answer, Asked, Bringer, CopyReason, EthernetFrameView, FramePort, FrameSource, Holding, Keep,
    Lent, LinkSnapshot, LinkState, More, NeverHeld, NoPlace, PortWakes, Priority, Slot, Taken, Way,
};
use oer::network::wire::ip::Dscp;
use oer::network::{EthernetHeader, Eui48};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_time_values::Duration;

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
    const STATIONS: usize = 0;
    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, _: Eui48, _: Priority) -> Way {
        self.raised = Raised::Something;
        Way::Raised(Asked::ANY)
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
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
        } = write(Asked::ANY, &mut Slot::new(frame.room()))
        {
            frame.holds(written.octets());
            self.plug.out.send();
            if more != More::NONE {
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
    const BRINGER: Bringer = Bringer::TakesTheHart;
    type Held = NeverHeld;
    type CopyPlace = NoPlace;

    fn take_places(&mut self, _: impl FnMut() -> Option<Self::CopyPlace>) {}

    fn poll_home(&mut self, _: &mut Context<'_>, _: impl FnMut(Self::CopyPlace)) -> Poll<()> {
        Poll::Ready(())
    }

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
            changes: 0,
        }
    }
}

#[cfg(test)]
mod tests;
