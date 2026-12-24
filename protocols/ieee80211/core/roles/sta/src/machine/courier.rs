//! What the station's commands to its engine wait on: a ticket a kind, and the block of its next
//! frame. Each is here, or with the engine until the command's end brings it back.

use oer_protocols_ieee80211_core_datapath::engine::{
    Asks, FrameOrder, Frames, GivenFrame, StationCommand, StationTickets, TicketOf, Windows,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use super::{StaTxTag, StaTypes};
use crate::epoch::LinkEpoch;

/// The tickets of a station's commands, one of each kind, and the block of its frames: the
/// composition gives them with its lane, and a finished station gives them back
/// ([`StaFinalOutput::Permits`](super::StaFinalOutput::Permits)).
pub struct StationPermits<T: StaTypes> {
    pub tickets: StationTickets<T::Ticket>,
    /// The block that the port lent for the first frame.
    pub block: T::Block,
}

/// A ticket of one kind, and what the engine's command of that kind is for, `W`.
pub(super) enum Permit<T, W> {
    Home(T),
    /// The engine has it with the command.
    Out(W),
}

impl<T, W> Permit<T, W> {
    /// The ticket, for a command that is for `what`.
    fn take(&mut self, what: W) -> Option<T> {
        match core::mem::replace(self, Self::Out(what)) {
            Self::Home(ticket) => Some(ticket),
            out @ Self::Out(_) => {
                *self = out;
                None
            }
        }
    }

    /// The ticket came back: what its command was for.
    fn back(&mut self, ticket: T) -> Option<W> {
        match core::mem::replace(self, Self::Home(ticket)) {
            Self::Out(what) => Some(what),
            Self::Home(_) => None,
        }
    }
}

/// An ask for an agreement: of which connection, and of which TID.
pub(super) type Asking = (LinkEpoch, WmmUserPriority);

/// The station's frame.
pub(super) enum Frame<T: StaTypes> {
    /// None is on its way: the block of the next.
    Home(TicketOf<Frames, T::Ticket>, T::Block),
    /// This one is.
    Out(StaTxTag),
}

/// The commands of a station.
pub(super) enum Courier<T: StaTypes> {
    /// The station runs, or finished with a command on its way.
    Holds {
        frame: Frame<T>,
        ask: Permit<TicketOf<Asks, T::Ticket>, Asking>,
        agreement: Permit<TicketOf<Windows, T::Ticket>, ()>,
    },
    /// A finished station gave its permits back.
    Empty,
}

impl<T: StaTypes> Courier<T> {
    pub(super) fn new(permits: StationPermits<T>) -> Self {
        let StationPermits {
            tickets:
                StationTickets {
                    frame,
                    ask,
                    agreement,
                },
            block,
        } = permits;
        Self::Holds {
            frame: Frame::Home(frame, block),
            ask: Permit::Home(ask),
            agreement: Permit::Home(agreement),
        }
    }

    /// Whether a frame may be given.
    pub(super) const fn has_block(&self) -> bool {
        matches!(
            self,
            Self::Holds {
                frame: Frame::Home(..),
                ..
            }
        )
    }

    /// Whether an agreement may be asked for.
    pub(super) const fn may_ask(&self) -> bool {
        matches!(
            self,
            Self::Holds {
                ask: Permit::Home(_),
                ..
            }
        )
    }

    /// Give the frame `tag` that `write` encodes, as `order` says; `None` when one is on its way.
    ///
    /// # Errors
    ///
    /// `write` encoded none.
    pub(super) fn frame(
        &mut self,
        tag: StaTxTag,
        order: FrameOrder,
        write: impl FnOnce(&mut [u8]) -> Option<usize>,
    ) -> Result<Option<Command<T>>, NotEncoded> {
        let Self::Holds { frame, .. } = self else {
            return Ok(None);
        };
        match core::mem::replace(frame, Frame::Out(tag)) {
            Frame::Home(ticket, block) => match GivenFrame::encode(block, order, write) {
                Ok(given) => Ok(Some(StationCommand::Frame(ticket, given))),
                Err(block) => {
                    *frame = Frame::Home(ticket, block);
                    Err(NotEncoded)
                }
            },
            out @ Frame::Out(_) => {
                *frame = out;
                Ok(None)
            }
        }
    }

    /// The frame that was on its way ended, and its block came home: which it was.
    pub(super) fn frame_ended(
        &mut self,
        ticket: TicketOf<Frames, T::Ticket>,
        block: T::Block,
    ) -> Option<StaTxTag> {
        let Self::Holds { frame, .. } = self else {
            return None;
        };
        match core::mem::replace(frame, Frame::Home(ticket, block)) {
            Frame::Out(tag) => Some(tag),
            Frame::Home(..) => None,
        }
    }

    /// Ask the access point for the agreement `asked`; `None` while an ask is on its way.
    pub(super) fn ask(&mut self, whose: Asking, asked: AgreementAsk) -> Option<Command<T>> {
        let Self::Holds { ask, .. } = self else {
            return None;
        };
        Some(StationCommand::Ask(ask.take(whose)?, asked))
    }

    /// The ask that was on its way ended: whose it was.
    pub(super) fn asked(&mut self, ticket: TicketOf<Asks, T::Ticket>) -> Option<Asking> {
        match self {
            Self::Holds { ask, .. } => ask.back(ticket),
            Self::Empty => None,
        }
    }

    /// The ticket of a word about an agreement, when it is here.
    pub(super) fn agreement(&mut self) -> Option<TicketOf<Windows, T::Ticket>> {
        match self {
            Self::Holds { agreement, .. } => agreement.take(()),
            Self::Empty => None,
        }
    }

    pub(super) fn agreed(&mut self, ticket: TicketOf<Windows, T::Ticket>) {
        if let Self::Holds { agreement, .. } = self {
            let _: Option<()> = agreement.back(ticket);
        }
    }

    /// Everything, once nothing is on its way.
    pub(super) fn give(&mut self) -> Option<StationPermits<T>> {
        match core::mem::replace(self, Self::Empty) {
            Self::Holds {
                frame: Frame::Home(frame, block),
                ask: Permit::Home(ask),
                agreement: Permit::Home(agreement),
            } => Some(StationPermits {
                tickets: StationTickets {
                    frame,
                    ask,
                    agreement,
                },
                block,
            }),
            holds => {
                *self = holds;
                None
            }
        }
    }
}

/// A command of the station's.
pub(super) type Command<T> = StationCommand<<T as StaTypes>::Ticket, <T as StaTypes>::Block>;

/// The station could not encode a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct NotEncoded;
