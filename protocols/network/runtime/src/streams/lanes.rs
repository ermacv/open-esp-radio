//! What crosses between an application and the service, for one seat. Nothing of it can be refused,
//! and nobody waits for room:
//!
//! - **a block has its link** ([`BlockLane`]): rooms, texts to send and texts received each go by a
//!   lane that takes every one. The service grants a room, and gives a text, only while the
//!   application has fewer than its share: it hears by two bells that it has one less. A block that
//!   is let go is the pool's by itself, whoever of the two has it;
//! - **everything else is a state** that one side writes and the other reads: what the application
//!   wants of its connection ([`Wants`]), how the connection stands ([`Told`]), and how its text
//!   fares ([`Fares`]). A later one takes the place of an earlier: each stands for those before it.
//!
//! Both are tasks of one executor, so a call on either side is whole for the other. An application
//! that leaves its connection takes out of here all that is of it, in that call: what the service
//! writes next is behind the word that it left.

use core::cell::Cell;
use core::mem::MaybeUninit;

use crate::boundary::{Back, Bell};
use oer_protocols_network_core::{Block, BlockLane, ConnectionOptions, End, Remote};

use super::connection::Acknowledged;
use super::seat::{NotOpened, Seat};

/// Whom to connect to, and how.
#[derive(Clone, Copy)]
pub(crate) struct Call {
    pub(super) remote: Remote,
    pub(super) options: ConnectionOptions,
}

/// Which of a service's listeners a seat is of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ListenerNumber(pub(super) usize);

/// What a seat is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Role {
    /// It opens connections, or was not asked yet.
    Client,
    /// It takes those of the listener so numbered.
    Serves(ListenerNumber),
}

/// What an application wants of the service, since it heard the last of it.
#[derive(Clone, Copy)]
pub(super) enum Wants {
    Nothing,
    /// This connection, and none that it had.
    Calls(Call),
    /// The next stranger's connection, and none that it had.
    Accepts,
    /// Its stream ends after the texts that it sent.
    Finishes,
    /// Its connection ends now.
    Aborts,
    /// No connection any more.
    Leaves,
}

/// The peer's half of a connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Peer {
    Speaks,
    /// It closed its half, and all of it went before.
    Closed,
}

/// How the connection that an application asked for stands.
#[derive(Clone, Copy, Debug)]
pub(super) enum Told {
    /// There is none yet.
    Nothing,
    Refused(NotOpened),
    Open {
        remote: Remote,
        peer: Peer,
    },
    Ended {
        remote: Remote,
        peer: Peer,
        end: End,
    },
}

/// How a writer's text fares.
#[derive(Clone, Copy, Debug)]
pub(super) enum Fares {
    /// Nobody asks.
    Untold,
    Asked,
    Told(Acknowledged),
}

/// Whether the service still has these lanes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Service {
    Runs,
    /// The network ended: nobody hears the application any more, and nothing comes for it.
    Gone,
}

/// What both sides have of a seat's lanes.
pub(super) struct Lanes<'a, 'm, B, const SIZE: usize> {
    /// The stream's texts, to send.
    pub(super) texts: BlockLane<'m, B, SIZE>,
    pub(super) wants: Cell<Wants>,
    pub(super) role: Cell<Role>,
    /// Rung at each of the three above, and at a question.
    pub(super) spoke: Bell,
    /// Rung once for each granted block that the application has no more.
    pub(super) rooms: Bell,
    /// Rung once for each received text's block that the application has no more.
    pub(super) read: Bell,
    /// Where the application's side comes back as its seat goes.
    pub(super) last: Back<SideOf<'a, 'm, B, SIZE>>,
    /// Blocks to write in.
    pub(super) grants: BlockLane<'m, B, SIZE>,
    pub(super) fares: Cell<Fares>,
    /// Rung at what the writer waits for.
    pub(super) writer: Bell,
    /// Texts of the peer's.
    pub(super) received: BlockLane<'m, B, SIZE>,
    pub(super) told: Cell<Told>,
    /// Rung at what the reader waits for, or who waits for a connection.
    pub(super) reader: Bell,
    service: Cell<Service>,
}

impl<'m, B, const SIZE: usize> Lanes<'_, 'm, B, SIZE> {
    const fn new() -> Self {
        Self {
            texts: BlockLane::new(),
            wants: Cell::new(Wants::Nothing),
            role: Cell::new(Role::Client),
            spoke: Bell::new(),
            rooms: Bell::new(),
            read: Bell::new(),
            last: Back::new(),
            grants: BlockLane::new(),
            fares: Cell::new(Fares::Untold),
            writer: Bell::new(),
            received: BlockLane::new(),
            told: Cell::new(Told::Nothing),
            reader: Bell::new(),
            service: Cell::new(Service::Runs),
        }
    }

    /// Whether the network ended.
    #[optimize(speed)] pub(super) fn is_gone(&self) -> bool {
        self.service.get() == Service::Gone
    }

    /// Whether nothing written goes any more.
    pub(super) fn is_over(&self) -> bool {
        self.is_gone() || matches!(self.told.get(), Told::Ended { .. })
    }

    /// The application wants this, and nothing that it said before and was not heard.
    pub(super) fn says(&self, wants: Wants) {
        if !self.is_gone() {
            self.wants.set(wants);
            self.spoke.ring();
        }
    }

    /// The stream's next text; let go if nobody sends it any more.
    #[optimize(speed)] pub(super) fn sends(&self, text: Block<'m, B, SIZE>) {
        if !self.is_gone() {
            self.texts.put(text);
            self.spoke.ring();
        }
    }

    /// Ask how the text fares, if nobody did.
    pub(super) fn asks(&self) {
        if let Fares::Untold = self.fares.get() {
            self.fares.set(Fares::Asked);
            self.spoke.ring();
        }
    }

    /// The service tells the application how its connection stands.
    pub(super) fn tells(&self, told: Told) {
        self.told.set(told);
        self.reader.ring();
        self.writer.ring();
    }

    /// The network ended: what was said and not heard is let go.
    pub(super) fn ends(&self) {
        while self.texts.take().is_some() {}
        self.service.set(Service::Gone);
        self.reader.ring();
        self.writer.ring();
    }

    /// Take out all that is of a connection.
    fn leaves(&self) {
        while self.texts.take().is_some() {}
        while self.grants.take().is_some() {
            self.rooms.ring();
        }
        while self.received.take().is_some() {
            self.read.ring();
        }
        self.told.set(Told::Nothing);
        self.fares.set(Fares::Untold);
    }

    /// As a new seat's, whose last holder is gone.
    pub(super) fn again(&self) {
        self.leaves();
        self.wants.set(Wants::Nothing);
        self.role.set(Role::Client);
        for bell in [
            &self.spoke,
            &self.rooms,
            &self.read,
            &self.writer,
            &self.reader,
        ] {
            bell.take();
        }
        self.service.set(Service::Runs);
    }
}

/// What the writer and its rooms say.
pub(super) struct Voice<'a, 'm, B, const SIZE: usize> {
    pub(super) lanes: &'a Lanes<'a, 'm, B, SIZE>,
    pub(super) speaks: Cell<Speaks>,
}

/// Whether an application may still write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Speaks {
    Stream,
    /// It finished its stream.
    Finished,
    /// The connection ended, or the service.
    Over,
}

/// Where a seat is in its life.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Life {
    Rests,
    /// It wants a connection, and has none.
    Opens,
    /// It has one.
    Connected,
}

/// What the reader told of the peer's half.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Heard {
    Stream,
    Finished,
}

/// The application's side of a seat's lanes. It stays in their storage: what
/// moves is a reference to it.
pub(super) struct Side<'a, 'm, B, const SIZE: usize> {
    pub(super) voice: Voice<'a, 'm, B, SIZE>,
    pub(super) life: Life,
    pub(super) heard: Heard,
}

impl<B, const SIZE: usize> Side<'_, '_, B, SIZE> {
    /// Leave the connection, or the asking for one: its blocks go home, and
    /// nobody hears of it here any more.
    pub(super) fn leaves(&mut self) {
        if self.life == Life::Rests {
            return;
        }
        self.rests();
        self.voice.lanes.says(Wants::Leaves);
    }

    /// Back to what a new seat's side is.
    pub(super) fn rests(&mut self) {
        self.voice.lanes.leaves();
        self.voice.speaks.set(Speaks::Stream);
        self.heard = Heard::Stream;
        self.life = Life::Rests;
    }
}

/// A reference to a side, which is what crosses at a seat's end.
pub(super) type SideOf<'a, 'm, B, const SIZE: usize> = &'a mut Side<'a, 'm, B, SIZE>;

/// The storage of one seat: its lanes, and the application's side of them.
pub struct StreamLanes<'a, 'm, B, const SIZE: usize> {
    lanes: Lanes<'a, 'm, B, SIZE>,
    // Made when the lanes are split.
    application: MaybeUninit<Side<'a, 'm, B, SIZE>>,
}

impl<'a, 'm, B, const SIZE: usize> StreamLanes<'a, 'm, B, SIZE> {
    pub(super) const fn empty() -> Self {
        Self {
            lanes: Lanes::new(),
            application: MaybeUninit::uninit(),
        }
    }

    /// The application's seat, and the lanes for the service.
    pub(super) fn split(&'a mut self) -> (Seat<'a, 'm, B, SIZE>, &'a Lanes<'a, 'm, B, SIZE>) {
        let Self { lanes, application } = self;
        let lanes = &*lanes;
        let side = application.write(Side {
            voice: Voice {
                lanes,
                speaks: Cell::new(Speaks::Stream),
            },
            life: Life::Rests,
            heard: Heard::Stream,
        });
        (Seat::new(side), lanes)
    }
}

#[cfg(test)]
mod tests;
