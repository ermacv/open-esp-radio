//! What crosses between an application and the service, for one seat.
//!
//! **Every lane has a slot for all that can enter it,** so nobody is refused
//! and nobody waits for room:
//!
//! - a block of the seat's `given` is in one place at a time: in `grants`, with
//!   the application, in `up`, or in the core's store. The service grants one
//!   only while those are fewer: it hears by a bell that the application has one less;
//! - a block of its `read` is in `down` or with the application, which says by another bell that
//!   it has one less;
//! - a block that is let go is the pool's by itself, whoever of the two has it;
//! - each word goes once in a connection, and the next one's go only after
//!   both [`Grant::Rested`] and [`Down::Rested`] were read.
//!
//! The words are counted at [`UP_WORDS`] and [`DOWN_WORDS`]. The service checks
//! the depths when it compiles.

use core::cell::Cell;

use crate::boundary::{Bell, Queue, Receiver, Sender, put};
use oer_protocols_network_core::{
    Block, ConnectionOptions, Delivery, End, ReceivedText, Remote, StreamLength,
};

use super::seat::{NotOpened, Seat};

/// Words `up` may hold beside the blocks: [`Up::Asks`], [`Up::Finishes`],
/// [`Up::Aborts`] and [`Up::Left`]. A seat's first two, [`Up::Serves`] and
/// [`Up::Opens`], go when nothing else is there. `grants` holds one less:
/// [`Grant::Over`], [`Grant::Rested`] and [`Grant::Gone`].
const UP_WORDS: usize = 4;
/// Words `down` may hold beside the texts: [`Down::Finished`],
/// [`Down::Ended`], [`Down::Gone`], and [`Down::Opened`] or [`Down::Refused`]
/// or [`Down::Rested`], of which there is one at a time.
const DOWN_WORDS: usize = 4;
/// An answer, its connection's end, and the service's.
pub(super) const ANSWERS: usize = 3;

/// How deep `UP` is for a table whose connections hold `blocks` given ones.
#[must_use]
pub const fn up_lane(blocks: usize) -> usize {
    blocks.saturating_add(UP_WORDS)
}

/// How deep `DOWN` is for `read` texts out at once.
#[must_use]
pub const fn down_lane(read: usize) -> usize {
    read.saturating_add(DOWN_WORDS)
}

/// Whom to connect to, and how: beside [`Up::Opens`], as only a client says it.
pub(crate) struct Call {
    pub(super) remote: Remote,
    pub(super) options: ConnectionOptions,
}

/// Which of a service's listeners a seat is of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ListenerNumber(pub(super) usize);

/// What an application tells the service.
pub(super) enum Up<'m, B, const SIZE: usize> {
    /// The seat is a server's, of the listener so numbered.
    Serves(ListenerNumber),
    /// It wants a connection: the call's, or the next stranger's.
    Opens,
    /// The stream's next text.
    Text(Block<'m, B, SIZE>),
    /// It asks how its text fares.
    Asks,
    /// The stream ends after the texts before this.
    Finishes,
    Aborts,
    /// It has no connection any more, and sent home what lay in its lanes.
    Left,
}

/// What the service tells the writer.
pub(super) enum Grant<'m, B, const SIZE: usize> {
    Room(Block<'m, B, SIZE>),
    /// The connection ended.
    Over,
    /// The last word of a connection that was left.
    Rested,
    /// The service ended.
    Gone,
}

/// What the service tells the reader.
pub(super) enum Down<'m, B, const SIZE: usize> {
    Opened(Remote),
    Refused(NotOpened),
    Text(ReceivedText<'m, B, SIZE>),
    /// The peer closed its half, and all of it went before.
    Finished,
    Ended(End),
    /// The last word of a connection that was left.
    Rested,
    /// The service ended.
    Gone,
}

/// How a writer's text fares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Answer {
    Open {
        acknowledged: StreamLength,
        delivery: Delivery,
    },
    Over,
}

/// What the writer and its rooms say.
pub(super) struct Voice<'a, 'm, B, const SIZE: usize, const UP: usize> {
    pub(super) up: Sender<'a, Up<'m, B, SIZE>, UP>,
    pub(super) speaks: Cell<Speaks>,
    /// Rung once for each granted block that the application has no more.
    pub(super) rooms: &'a Bell,
    /// The service ended: nobody hears `up` any more.
    ended: &'a Bell,
}

impl<'m, B, const SIZE: usize, const UP: usize> Voice<'_, 'm, B, SIZE, UP> {
    /// Tell the service, unless it ended: what the word brings is let go then.
    pub(super) fn says(&self, up: Up<'m, B, SIZE>) {
        if self.ended.count() == 0 {
            put(&self.up, up);
        }
    }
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
    /// Nothing is in its lanes.
    Rests,
    /// It wants a connection, and has none.
    Opens,
    /// It has one.
    Connected,
    /// It left one, whose last word is not read yet in these lanes.
    Leaves(Unread),
    /// The service ended.
    Gone,
}

/// Which lanes may still hold a left connection's words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Unread {
    Both,
    Grants,
    Down,
}

/// What the reader knows of the end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Heard {
    Stream,
    Ended(End),
    Gone,
}

/// Whether an answer is on its way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Asked {
    Nothing,
    Progress,
}

/// The application's side of a seat's lanes. It stays in their storage: what
/// moves is a reference to it.
pub(super) struct Side<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    pub(super) call: Sender<'a, Call, 1>,
    pub(super) voice: Voice<'a, 'm, B, SIZE, UP>,
    pub(super) grants: Receiver<'a, Grant<'m, B, SIZE>, UP>,
    pub(super) down: Receiver<'a, Down<'m, B, SIZE>, DOWN>,
    /// Rung once for each text's block that the application has no more.
    pub(super) read: &'a Bell,
    pub(super) answers: Receiver<'a, Answer, ANSWERS>,
    /// Where this goes as its seat goes.
    pub(super) last: &'a LastOf<'a, 'm, B, SIZE, UP, DOWN, READ>,
    pub(super) life: Life,
    pub(super) heard: Heard,
    pub(super) asked: Asked,
}

impl<'m, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Side<'_, 'm, B, SIZE, UP, DOWN, READ>
{
    /// Leave the connection, or the asking for one: its blocks go home, and
    /// nobody hears of it here any more.
    pub(super) fn leaves(&mut self) {
        if !matches!(self.life, Life::Opens | Life::Connected) {
            return;
        }
        self.life = Life::Leaves(Unread::Both);
        self.clears();
        if self.life != Life::Gone {
            self.voice.says(Up::Left);
        }
    }

    /// Send home what a left connection's lanes hold, up to its last word in
    /// each. After both, the seat rests.
    pub(super) fn clears(&mut self) {
        let Life::Leaves(mut unread) = self.life else {
            return;
        };
        // The reader took that word from its lane, which has no other.
        let mut gone = self.heard == Heard::Gone;
        while let Some(grant) = self.grants.try_receive() {
            match grant {
                Grant::Room(block) => {
                    drop(block);
                    self.voice.rooms.ring();
                }
                Grant::Over => {}
                Grant::Rested if unread == Unread::Grants => return self.rests(),
                Grant::Rested => unread = Unread::Down,
                Grant::Gone => gone = true,
            }
        }
        while let Some(down) = self.down.try_receive() {
            match down {
                Down::Text(text) => {
                    drop(text);
                    self.read.ring();
                }
                Down::Opened(_) | Down::Refused(_) | Down::Finished | Down::Ended(_) => {}
                Down::Rested if unread == Unread::Down => return self.rests(),
                Down::Rested => unread = Unread::Grants,
                Down::Gone => gone = true,
            }
        }
        self.life = if gone {
            Life::Gone
        } else {
            Life::Leaves(unread)
        };
    }

    fn rests(&mut self) {
        while self.answers.try_receive().is_some() {}
        self.voice.speaks.set(Speaks::Stream);
        self.heard = Heard::Stream;
        self.asked = Asked::Nothing;
        self.life = Life::Rests;
    }

    /// Let go what is in here: nobody reads these lanes any more.
    pub(super) fn empties(&self) {
        while self.grants.try_receive().is_some() {}
        while self.down.try_receive().is_some() {}
    }

    /// Back to what a new seat's side is: the service heard that its seat was dropped.
    pub(super) fn again(&mut self) {
        self.empties();
        self.rests();
    }
}

/// A reference to a side, which is what crosses at a seat's end.
pub(super) type SideOf<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> = &'a mut Side<'a, 'm, B, SIZE, UP, DOWN, READ>;

/// Where a side goes back by.
type LastOf<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> =
    Sender<'a, SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>;

/// The storage of one seat: its lanes, and the application's side of them.
///
/// `UP` is [`up_lane`] of the table's `BLOCKS`, `DOWN` is [`down_lane`] of
/// `READ`, and `READ` the most texts a seat's reader has out.
pub struct StreamLanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    call: Queue<Call, 1>,
    up: Queue<Up<'m, B, SIZE>, UP>,
    grants: Queue<Grant<'m, B, SIZE>, UP>,
    down: Queue<Down<'m, B, SIZE>, DOWN>,
    rooms: Bell,
    read: Bell,
    ended: Bell,
    answers: Queue<Answer, ANSWERS>,
    /// A dropped seat's last message.
    last: Queue<SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>,
    // Made when the lanes are split.
    says_last: Option<LastOf<'a, 'm, B, SIZE, UP, DOWN, READ>>,
    application: Option<Side<'a, 'm, B, SIZE, UP, DOWN, READ>>,
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    StreamLanes<'_, '_, B, SIZE, UP, DOWN, READ>
{
    pub(super) const fn empty() -> Self {
        Self {
            call: Queue::empty(),
            up: Queue::empty(),
            grants: Queue::empty(),
            down: Queue::empty(),
            rooms: Bell::new(),
            read: Bell::new(),
            ended: Bell::new(),
            answers: Queue::empty(),
            last: Queue::empty(),
            says_last: None,
            application: None,
        }
    }
}

/// The service's ends that hear.
pub(super) struct Ears<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    pub(super) call: Receiver<'a, Call, 1>,
    pub(super) up: Receiver<'a, Up<'m, B, SIZE>, UP>,
    /// The blocks that the application has no more: granted ones, and texts'.
    pub(super) rooms: &'a Bell,
    pub(super) read: &'a Bell,
    ended: &'a Bell,
    pub(super) last: Receiver<'a, SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>,
}

/// However the service ends, what it never heard is let go, and nothing comes after it.
impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> Drop
    for Ears<'_, '_, B, SIZE, UP, DOWN, READ>
{
    fn drop(&mut self) {
        self.ends();
    }
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Ears<'_, '_, B, SIZE, UP, DOWN, READ>
{
    /// Hear nothing any more: what was said and not heard is let go.
    pub(super) fn ends(&self) {
        while self.up.try_receive().is_some() {}
        self.ended.ring();
    }

    /// Whether [`Self::ends`] came.
    pub(super) const fn is_over(&self) -> bool {
        self.ended.count() != 0
    }

    /// As a new seat's, whose last holder is gone.
    pub(super) fn again(&self) {
        while self.call.try_receive().is_some() {}
        while self.up.try_receive().is_some() {}
        self.rooms.take();
        self.read.take();
        self.ended.take();
    }
}

/// The service's ends that speak. Whatever ends the network, [`Service::end`](crate::Service::end) or
/// a drop, each lane has its last word from this.
pub(super) struct Mouth<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize> {
    pub(super) grants: Sender<'a, Grant<'m, B, SIZE>, UP>,
    pub(super) down: Sender<'a, Down<'m, B, SIZE>, DOWN>,
    pub(super) answers: Sender<'a, Answer, ANSWERS>,
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize> Drop
    for Mouth<'_, '_, B, SIZE, UP, DOWN>
{
    fn drop(&mut self) {
        self.ends();
    }
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize> Mouth<'_, '_, B, SIZE, UP, DOWN> {
    /// The last word in each lane.
    pub(super) fn ends(&self) {
        put(&self.grants, Grant::Gone);
        put(&self.down, Down::Gone);
        put(&self.answers, Answer::Over);
    }
}

/// The application's seat, and the service's two ends.
type Split<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> = (
    Seat<'a, 'm, B, SIZE, UP, DOWN, READ>,
    Ears<'a, 'm, B, SIZE, UP, DOWN, READ>,
    Mouth<'a, 'm, B, SIZE, UP, DOWN>,
);

/// Split `lanes` into the application's seat and the service's ends.
pub(super) fn split<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
>(
    lanes: &'a mut StreamLanes<'a, 'm, B, SIZE, UP, DOWN, READ>,
) -> Split<'a, 'm, B, SIZE, UP, DOWN, READ> {
    let StreamLanes {
        call,
        up,
        grants,
        down,
        rooms,
        read,
        ended,
        answers,
        last,
        says_last,
        application,
    } = lanes;
    let (rooms, read, ended) = (&*rooms, &*read, &*ended);
    let (call_sender, call) = call.split();
    let (up_sender, up) = up.split();
    let (grants, grants_receiver) = grants.split();
    let (down, down_receiver) = down.split();
    let (answers, answers_receiver) = answers.split();
    let (last_sender, last) = last.split();
    let side = application.insert(Side {
        call: call_sender,
        voice: Voice {
            up: up_sender,
            speaks: Cell::new(Speaks::Stream),
            rooms,
            ended,
        },
        grants: grants_receiver,
        down: down_receiver,
        read,
        answers: answers_receiver,
        last: says_last.insert(last_sender),
        life: Life::Rests,
        heard: Heard::Stream,
        asked: Asked::Nothing,
    });
    (
        Seat::new(side),
        Ears {
            call,
            up,
            rooms,
            read,
            ended,
            last,
        },
        Mouth {
            grants,
            down,
            answers,
        },
    )
}

#[cfg(test)]
mod tests;
