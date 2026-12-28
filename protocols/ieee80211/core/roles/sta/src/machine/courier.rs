//! What the station's commands to its engine wait on: a ticket a kind, the block of its next
//! frame, and the places in which a link's facts and keys cross. Each is here, or with the engine
//! until the command's end brings it back.

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{InterfaceProtection, StationHe, StationReceive};
use oer_protocols_ieee80211_core_datapath::engine::{
    Done, EmptyGroupRoom, EmptyKeyRoom, EmptyLinkRoom, EmptyRooms, FrameEnd, FrameKeys, FrameOrder,
    GivenFrame, GroupWord, Keys, LetGo, LinkFacts, NewKey, Permit, SaysHow, StationCommand,
    StationEnd, StationIs, StationTickets, Then, TicketOf, Watched, kind,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, AgreementAsk};
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmUserPriority};

use super::{StaTxTag, StaTypes};
use crate::epoch::LinkEpoch;

/// The tickets of a station's commands, one of each kind, the block of its frames and the places
/// of a link's facts and of its keys, which lie in statics: the
/// composition gives them with its lane, and a finished station gives them back
/// ([`StaFinalOutput::Permits`](super::StaFinalOutput::Permits)).
pub struct StationPermits<T: StaTypes, K: 'static> {
    pub tickets: StationTickets<T::Ticket>,
    /// The block that the port lent for the first frame. Each has room for
    /// [`STA_FRAME_CAPACITY`](super::STA_FRAME_CAPACITY) octets.
    pub block: T::Block,
    pub link: EmptyLinkRoom<K>,
    pub pairwise: EmptyKeyRoom,
    pub group: EmptyGroupRoom,
    /// The right to ask the curve's engine.
    pub curve: T::Curve,
}

impl<T: StaTypes, K> StationPermits<T, K> {
    /// Give the block back to the port, which lent it: the command that does it, and what is left until that
    /// one's end.
    pub fn returns(self) -> (Command<T, K>, StationReturns<T, K>) {
        let Self {
            tickets:
                StationTickets {
                    frame,
                    ask,
                    agreement,
                    watch,
                    link: links,
                    unlink,
                    release,
                    rest,
                    receive,
                    he,
                    is,
                    stop,
                    back,
                },
            block,
            link,
            pairwise,
            group,
            curve,
        } = self;
        let left = StationReturns {
            frame,
            ask,
            agreement,
            watch,
            links,
            unlink,
            release,
            rest,
            receive,
            he,
            is,
            stop,
            link,
            pairwise,
            group,
            curve,
        };
        (StationCommand::Return(back, block), left)
    }
}

/// The permits of a station whose block is on its way to the port.
pub struct StationReturns<T: StaTypes, K: 'static> {
    frame: Ticket<kind::Frame, T>,
    ask: Ticket<kind::Ask, T>,
    agreement: Ticket<kind::Agreement, T>,
    watch: Ticket<kind::Watch, T>,
    links: Ticket<kind::Link, T>,
    unlink: Ticket<kind::Unlink, T>,
    release: Ticket<kind::Release, T>,
    rest: Ticket<kind::Rest, T>,
    receive: Ticket<kind::Receive, T>,
    he: Ticket<kind::He, T>,
    is: Ticket<kind::Is, T>,
    stop: Ticket<kind::Stop, T>,
    link: EmptyLinkRoom<K>,
    pairwise: EmptyKeyRoom,
    group: EmptyGroupRoom,
    curve: T::Curve,
}

impl<T: StaTypes, K> StationReturns<T, K> {
    /// The port has the block, as the end of its command says by its ticket: what the composition's own
    /// memory is put together of again.
    pub fn returned(self, back: TicketOf<kind::Return, T::Ticket>) -> StationLeft<T, K> {
        StationLeft {
            tickets: StationTickets {
                frame: self.frame,
                ask: self.ask,
                agreement: self.agreement,
                watch: self.watch,
                link: self.links,
                unlink: self.unlink,
                release: self.release,
                rest: self.rest,
                receive: self.receive,
                he: self.he,
                is: self.is,
                stop: self.stop,
                back,
            },
            link: self.link,
            pairwise: self.pairwise,
            group: self.group,
            curve: self.curve,
        }
    }
}

/// What a station leaves whose block the port has again: every ticket of its lane, for the lane's reunion,
/// the places of what crossed, and the right to ask the curve's engine.
pub struct StationLeft<T: StaTypes, K: 'static> {
    pub tickets: StationTickets<T::Ticket>,
    pub link: EmptyLinkRoom<K>,
    pub pairwise: EmptyKeyRoom,
    pub group: EmptyGroupRoom,
    pub curve: T::Curve,
}

/// The keys that a frame of the station's brings.
#[derive(Default)]
pub(super) struct Brings {
    pub(super) link_key: Option<NewKey>,
    pub(super) group_word: Option<GroupWord>,
}

/// What a frame's keys and its delivery do.
pub(super) enum With {
    /// The keys go before the frame.
    Before(Brings),
    /// The keys go before the frame, and its delivery lets the link's data go.
    BeforeAndReleases(Brings),
    /// The keys come with its delivery.
    Delivered(Brings),
    /// The link ends behind the frame.
    Unlink,
}

/// The ticket of a kind `W` of the station's commands.
type Ticket<W, T> = TicketOf<W, <T as StaTypes>::Ticket>;

/// The block of the station's frames, with their ticket.
type Block<T> = (Ticket<kind::Frame, T>, <T as StaTypes>::Block);

/// What the commands of a station wait on, a place a kind.
pub(super) struct Permits<T: StaTypes, K: 'static> {
    pub(super) frame: Permit<Block<T>, StaTxTag>,
    /// Of which connection's the ask is.
    ask: Permit<Ticket<kind::Ask, T>, LinkEpoch>,
    agreement: Permit<Ticket<kind::Agreement, T>, ()>,
    watch: Permit<Ticket<kind::Watch, T>, LinkEpoch>,
    link: Permit<(Ticket<kind::Link, T>, EmptyLinkRoom<K>), ()>,
    unlink: Permit<Ticket<kind::Unlink, T>, ()>,
    release: Permit<Ticket<kind::Release, T>, LetGo>,
    rest: Permit<Ticket<kind::Rest, T>, ()>,
    /// Of which connection's the rule is: an end of an earlier one's completes no step of the
    /// present one.
    receive: Permit<Ticket<kind::Receive, T>, LinkEpoch>,
    he: Permit<Ticket<kind::He, T>, ()>,
    is: Permit<Ticket<kind::Is, T>, StationIs>,
    stop: Permit<Ticket<kind::Stop, T>, ()>,
    /// It goes with the block once the station gave its permits.
    back: Permit<Ticket<kind::Return, T>, ()>,
    /// The places of keys: they are out with a frame that brings any.
    pairwise: Permit<EmptyKeyRoom, ()>,
    group: Permit<EmptyGroupRoom, ()>,
    /// The right to ask the curve's engine: out with an operation, back with its completion.
    curve: Permit<T::Curve, ()>,
}

/// The commands of a station.
pub(super) enum Courier<T: StaTypes, K: 'static> {
    /// The station runs, or finished with a command on its way.
    Holds(Permits<T, K>),
    /// A finished station gave its permits back.
    Empty,
}

impl<T: StaTypes, K> Courier<T, K> {
    pub(super) fn new(permits: StationPermits<T, K>) -> Self {
        let StationPermits {
            tickets,
            block,
            link,
            pairwise,
            group,
            curve,
        } = permits;
        Self::Holds(Permits {
            frame: Permit::Home((tickets.frame, block)),
            ask: Permit::Home(tickets.ask),
            agreement: Permit::Home(tickets.agreement),
            watch: Permit::Home(tickets.watch),
            link: Permit::Home((tickets.link, link)),
            unlink: Permit::Home(tickets.unlink),
            release: Permit::Home(tickets.release),
            rest: Permit::Home(tickets.rest),
            receive: Permit::Home(tickets.receive),
            he: Permit::Home(tickets.he),
            is: Permit::Home(tickets.is),
            stop: Permit::Home(tickets.stop),
            back: Permit::Home(tickets.back),
            pairwise: Permit::Home(pairwise),
            group: Permit::Home(group),
            curve: Permit::Home(curve),
        })
    }

    const fn permits(&self) -> Option<&Permits<T, K>> {
        match self {
            Self::Holds(permits) => Some(permits),
            Self::Empty => None,
        }
    }

    const fn permits_mut(&mut self) -> Option<&mut Permits<T, K>> {
        match self {
            Self::Holds(permits) => Some(permits),
            Self::Empty => None,
        }
    }

    /// Whether a frame may be given.
    pub(super) fn has_block(&self) -> bool {
        self.permits().is_some_and(|has| has.frame.is_home())
    }

    /// Whether the right to ask the curve's engine is here: no operation is on its way.
    pub(super) fn may_compute(&self) -> bool {
        self.permits().is_some_and(|has| has.curve.is_home())
    }

    /// The right to ask the curve's engine; `None` while an operation is on its way.
    pub(super) fn curve(&mut self) -> Option<T::Curve> {
        self.permits_mut()?.curve.take(())
    }

    /// An operation ended, and the right is here again.
    pub(super) fn curve_ended(&mut self, right: T::Curve) {
        if let Some(has) = self.permits_mut() {
            let _: Option<()> = has.curve.back(right);
        }
    }

    /// Whether an agreement may be asked for.
    pub(super) fn may_ask(&self) -> bool {
        self.permits().is_some_and(|has| has.ask.is_home())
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
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Option<Command<T, K>>, NotMade> {
        let Some(has) = self.permits_mut() else {
            return Ok(None);
        };
        let Some((ticket, block)) = has.frame.take(tag) else {
            return Ok(None);
        };
        match GivenFrame::encode(block, order, write) {
            Ok(given) => Ok(Some(StationCommand::Frame(ticket, given))),
            Err(block) => {
                let _: Option<StaTxTag> = has.frame.back((ticket, block));
                Err(NotMade)
            }
        }
    }

    /// The same frame `with` keys and what its delivery does. The places of keys are here whenever
    /// the block is: they come home with it.
    pub(super) fn with(&mut self, command: Command<T, K>, with: With) -> Command<T, K> {
        let StationCommand::Frame(ticket, given) = command else {
            return command;
        };
        let given = match with {
            With::Before(brings) => given.behind(self.keys(brings)),
            With::BeforeAndReleases(brings) => given.behind(self.keys(brings)).then(Then::Release),
            With::Delivered(brings) => given.then(Then::Keys(self.keys(brings))),
            With::Unlink => given.then(Then::Unlink),
        };
        StationCommand::Frame(ticket, given)
    }

    /// What `brings` has, in the places in which it crosses.
    fn keys(&mut self, brings: Brings) -> FrameKeys {
        let Some(has) = self.permits_mut() else {
            return FrameKeys::NONE;
        };
        let Brings {
            link_key,
            group_word,
        } = brings;
        Keys {
            pairwise: link_key.and_then(|key| Some(Occupied::fill(has.pairwise.take(())?, key))),
            group: group_word.and_then(|word| Some(Occupied::fill(has.group.take(())?, word))),
        }
    }

    /// The frame that was on its way ended, and its block and the places of its keys came home:
    /// which it was.
    fn frame_ended(
        &mut self,
        ticket: Ticket<kind::Frame, T>,
        block: T::Block,
        rooms: EmptyRooms,
    ) -> Option<StaTxTag> {
        let has = self.permits_mut()?;
        if let Some(room) = rooms.pairwise {
            let _: Option<()> = has.pairwise.back(room);
        }
        if let Some(room) = rooms.group {
            let _: Option<()> = has.group.back(room);
        }
        has.frame.back((ticket, block))
    }

    /// Ask the access point for the agreement `asked`; `None` while an ask is on its way.
    pub(super) fn ask(
        &mut self,
        whose: LinkEpoch,
        asked: AgreementAsk,
        how: SaysHow,
    ) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.ask.take(whose)?;
        Some(StationCommand::Ask(ticket, asked, how))
    }

    /// Tell the engine what `tid` has; `None` while such a word is on its way.
    pub(super) fn agreement(
        &mut self,
        tid: WmmUserPriority,
        agreed: Agreed,
    ) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.agreement.take(())?;
        Some(StationCommand::Agreement(ticket, tid, agreed))
    }

    /// Have the engine watch the TIDs `of` of the connection `epoch`; `None` while it watches.
    pub(super) fn watch(&mut self, epoch: LinkEpoch, of: Priorities) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.watch.take(epoch)?;
        Some(StationCommand::Watch(ticket, of))
    }

    /// Tell the engine `facts` of the link; `None` while a word of it is on its way.
    pub(super) fn link(&mut self, facts: LinkFacts<K>) -> Option<Command<T, K>> {
        let (ticket, room) = self.permits_mut()?.link.take(())?;
        Some(StationCommand::Link(ticket, Occupied::fill(room, facts)))
    }

    /// End the link; `None` while its end is on its way.
    pub(super) fn unlink(&mut self) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.unlink.take(())?;
        Some(StationCommand::Unlink(ticket))
    }

    /// Let the link's data go.
    pub(super) fn release(&mut self, when: LetGo) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.release.take(when)?;
        Some(StationCommand::Release(ticket, when))
    }

    /// Say nothing until the release from it.
    pub(super) fn rest(&mut self) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.rest.take(())?;
        Some(StationCommand::Rest(ticket))
    }

    /// Set the interface's receive rule for the connection `epoch`.
    pub(super) fn receive(
        &mut self,
        epoch: LinkEpoch,
        rule: StationReceive<K>,
        protection: InterfaceProtection,
    ) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.receive.take(epoch)?;
        Some(StationCommand::Receive(ticket, rule, protection))
    }

    /// Set the interface's HE state.
    pub(super) fn he(&mut self, he: StationHe) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.he.take(())?;
        Some(StationCommand::He(ticket, he))
    }

    /// Say where the station `is`.
    pub(super) fn is(&mut self, is: StationIs, how: SaysHow) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.is.take(is)?;
        Some(StationCommand::Is(ticket, is, how))
    }

    /// Leave the interface empty, the last word of a connection.
    pub(super) fn stop(&mut self) -> Option<Command<T, K>> {
        let ticket = self.permits_mut()?.stop.take(())?;
        Some(StationCommand::Stop(ticket))
    }

    /// A command ended, and what went with it is here again: what ended.
    pub(super) fn ended(&mut self, end: End<T, K>) -> Option<Ended> {
        if let StationEnd::Frame(ticket, end, block, rooms) = end {
            let tag = self.frame_ended(ticket, block, rooms)?;
            return Some(Ended::Frame(tag, end));
        }
        let has = self.permits_mut()?;
        match end {
            StationEnd::Frame(..) => None,
            StationEnd::Asked(ticket, end) => {
                has.ask.back(ticket).map(|asked| Ended::Asked(asked, end))
            }
            StationEnd::Agreed(ticket) => has.agreement.back(ticket).map(|()| Ended::Told),
            StationEnd::Watched(ticket, what) => has
                .watch
                .back(ticket)
                .map(|epoch| Ended::Watched(epoch, what)),
            StationEnd::Linked(ticket, _, room) => {
                has.link.back((ticket, room)).map(|()| Ended::Told)
            }
            StationEnd::Unlinked(ticket) => has.unlink.back(ticket).map(|()| Ended::Unlinked),
            StationEnd::Released(ticket, done) => has.release.back(ticket).map(|when| match when {
                LetGo::Now | LetGo::AsShown => Ended::Released(done),
                LetGo::FromRest => Ended::Told,
            }),
            StationEnd::Rested(ticket, _) => has.rest.back(ticket).map(|()| Ended::Told),
            StationEnd::Receives(ticket, _) => has.receive.back(ticket).map(Ended::Receives),
            StationEnd::He(ticket, _) => has.he.back(ticket).map(|()| Ended::Told),
            StationEnd::Is(ticket, end) => has.is.back(ticket).map(|is| Ended::Is(is, end)),
            StationEnd::Stopped(ticket) => has.stop.back(ticket).map(|()| Ended::Stopped),
            StationEnd::Returned(ticket) => has.back.back(ticket).map(|()| Ended::Told),
        }
    }

    /// Where everything is.
    pub(super) const fn whereabouts(&self) -> PermitsAt {
        match self {
            Self::Empty => PermitsAt::Given,
            Self::Holds(Permits {
                frame: Permit::Home(_),
                ask: Permit::Home(_),
                agreement: Permit::Home(_),
                watch: Permit::Home(_),
                link: Permit::Home(_),
                unlink: Permit::Home(_),
                release: Permit::Home(_),
                rest: Permit::Home(_),
                receive: Permit::Home(_),
                he: Permit::Home(_),
                is: Permit::Home(_),
                stop: Permit::Home(_),
                back: Permit::Home(_),
                pairwise: Permit::Home(_),
                group: Permit::Home(_),
                curve: Permit::Home(_),
            }) => PermitsAt::Owed,
            Self::Holds(_) => PermitsAt::Out,
        }
    }

    /// Everything, once nothing is on its way.
    pub(super) fn give(&mut self) -> Option<StationPermits<T, K>> {
        match core::mem::replace(self, Self::Empty) {
            Self::Holds(Permits {
                frame: Permit::Home((frame, block)),
                ask: Permit::Home(ask),
                agreement: Permit::Home(agreement),
                watch: Permit::Home(watch),
                link: Permit::Home((link, room)),
                unlink: Permit::Home(unlink),
                release: Permit::Home(release),
                rest: Permit::Home(rest),
                receive: Permit::Home(receive),
                he: Permit::Home(he),
                is: Permit::Home(is),
                stop: Permit::Home(stop),
                back: Permit::Home(back),
                pairwise: Permit::Home(pairwise),
                group: Permit::Home(group),
                curve: Permit::Home(curve),
            }) => Some(StationPermits {
                tickets: StationTickets {
                    frame,
                    ask,
                    agreement,
                    watch,
                    link,
                    unlink,
                    release,
                    rest,
                    receive,
                    he,
                    is,
                    stop,
                    back,
                },
                block,
                link: room,
                pairwise,
                group,
                curve,
            }),
            holds => {
                *self = holds;
                None
            }
        }
    }
}

/// Where the permits of a finished station are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermitsAt {
    /// The station gave them ([`StaFinalOutput::Permits`](super::StaFinalOutput::Permits)), the last
    /// thing that it owed of its run.
    Given,
    /// The station has them all: [`Station::poll_output`](super::Station::poll_output) gives them, behind
    /// what else it owes.
    Owed,
    /// A command is on its way, whose end brings them ([`StaInput::Ended`](super::StaInput::Ended)), or an
    /// operation of the curve's engine, whose completion does ([`Station::computed`](super::Station::computed)).
    Out,
}

/// What a command of the station's came to, for the machine.
pub(super) enum Ended {
    Frame(StaTxTag, FrameEnd),
    /// The request for an agreement of this connection.
    Asked(LinkEpoch, FrameEnd),
    /// The TIDs of this connection that were watched have this to say.
    Watched(LinkEpoch, Watched),
    /// The link ended, and its keys with it.
    Unlinked,
    /// The receive rule for this connection is set.
    Receives(LinkEpoch),
    /// The access point was told so far where the station is.
    Is(StationIs, FrameEnd),
    /// The link's data goes, or the link is over.
    Released(Done),
    /// The interface is empty.
    Stopped,
    /// Of a word nobody waits for: its ticket is here.
    Told,
}

/// A command of the station's.
pub(super) type Command<T, K> = StationCommand<<T as StaTypes>::Ticket, <T as StaTypes>::Block, K>;

/// The end of one.
pub(super) type End<T, K> = StationEnd<<T as StaTypes>::Ticket, <T as StaTypes>::Block, K>;

/// A frame was not made: its writer wrote none that its block holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct NotMade;
