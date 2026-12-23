//! The network's port: a channel of whole frames to the console.

use core::task::{Context, Poll};

use oer::network::EthernetHeader;
use oer::network::ethernet::{
    CopyReason, EthernetFrameView, FrameMeta, FramePort, FrameSource, Holding, Keep, LinkSnapshot,
    LinkState, NeverHeld, PortWakes, Slot, Taken, Unpublished, WorkLeft,
};
use oer_hil_services_ethernet::Frame;
use oer_portable_memory_hand_over::QueueNotify;

use crate::channel::End;

/// Frames under way each way.
pub const DEPTH: usize = 4;

/// The network's end of the channel. `W` tells it, and `P` the console.
pub struct HostPort<W: 'static, P: 'static> {
    end: End<Frame, Frame, DEPTH, W, P>,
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
    pub const fn new(end: End<Frame, Frame, DEPTH, W, P>) -> Self {
        Self {
            end,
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
        let mut frame = Frame::EMPTY;
        let octets = frame
            .of(meta.length)
            .ok_or(Unpublished::Port(Refusal::TooLong))?;
        fill(&mut Slot::new(octets, None)).map_err(Unpublished::Fill)?;
        // A frame refused here is filled again when there is room.
        self.end.try_send(frame).map_err(|_| {
            self.refused = Refused::Room;
            Unpublished::Port(Refusal::NoRoom)
        })?;
        self.refused = Refused::Nothing;
        Ok(())
    }
}

impl<W: QueueNotify, P: QueueNotify> PortWakes for HostPort<W, P> {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let received = self.end.poll_receive_ready(cx).is_ready();
        let room = self.refused == Refused::Room && self.end.poll_send_ready(cx).is_ready();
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
        let Some(frame) = self.end.try_receive() else {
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
            // It lies in this port's own copy, whatever its reader answers.
            read(view, Holding::Copied(CopyReason::Format));
        }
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
