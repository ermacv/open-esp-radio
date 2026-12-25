//! The network's port: its end of the cable to the console.

use core::task::{Context, Poll};

use oer::network::EthernetHeader;
use oer::network::ethernet::{
    CopyReason, EthernetFrameView, FrameMeta, FramePort, FrameSource, Holding, Keep, LinkSnapshot,
    LinkState, NeverHeld, PortWakes, Slot, Taken, Unpublished, WorkLeft,
};
use oer_portable_memory_hand_over::QueueNotify;

use crate::cable::Plug;

/// The network's end of the cable, as its port. `W` tells it, and `P` the console.
pub struct HostPort<W: 'static, P: 'static> {
    plug: Plug<W, P>,
    /// What the frame it refused last waits for.
    refused: Refused,
}

/// What a refused frame waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refused {
    Nothing,
    Room,
}

/// Why the port did not take a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The console has not taken those before it.
    NoRoom,
    /// Longer than a frame of the wire.
    TooLong,
}

impl<W, P> HostPort<W, P> {
    pub const fn new(plug: Plug<W, P>) -> Self {
        Self {
            plug,
            refused: Refused::Nothing,
        }
    }
}

impl<W: QueueNotify, P: QueueNotify> FramePort for HostPort<W, P> {
    type Refusal = Refusal;
    type Ticket = ();

    fn leaves(refusal: &Refusal) -> WorkLeft {
        match refusal {
            Refusal::NoRoom => WorkLeft::Waits,
            Refusal::TooLong => WorkLeft::Ends,
        }
    }

    fn publish<E>(
        &mut self,
        meta: FrameMeta,
        fill: impl FnOnce(&mut Slot<'_>) -> Result<(), E>,
    ) -> Result<(), Unpublished<Refusal, E>> {
        let Some(frame) = self.plug.out.vacant() else {
            self.refused = Refused::Room;
            return Err(Unpublished::Port(Refusal::NoRoom));
        };
        let octets = frame
            .of(meta.length)
            .ok_or(Unpublished::Port(Refusal::TooLong))?;
        // What a fill refuses is not sent: its place is the next frame's.
        fill(&mut Slot::new(octets, None)).map_err(Unpublished::Fill)?;
        self.plug.out.send();
        self.refused = Refused::Nothing;
        Ok(())
    }
}

impl<W: QueueNotify, P: QueueNotify> PortWakes for HostPort<W, P> {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let received = self.plug.came.poll_oldest(cx).is_ready();
        let room = self.refused == Refused::Room && self.plug.out.poll_next(cx).is_ready();
        if received || room {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl<W: QueueNotify, P: QueueNotify> FrameSource for HostPort<W, P> {
    type Notice = ();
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

    fn take_notice(&mut self) -> Option<()> {
        None
    }

    fn link(&self) -> LinkSnapshot {
        LinkSnapshot {
            state: LinkState::Up,
            epoch: 1,
        }
    }
}
