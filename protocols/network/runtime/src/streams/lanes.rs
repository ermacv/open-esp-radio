//! What crosses between an application and the service, for one seat.
//!
//! **Every lane has a slot for all that can enter it,** so nobody is refused
//! and nobody waits for room:
//!
//! - a block of the seat's `given` is in one place at a time: in `grants`, with
//!   the application, in `up`, or in the core's store. The service grants one
//!   only while those are fewer;
//! - a block of its `read` is in `down`, with the application, or in `read`;
//! - each word goes once in a connection, and the next one's go only after
//!   both [`Grant::Rested`] and [`Down::Rested`] were read.
//!
//! The words are counted at [`UP_WORDS`] and [`DOWN_WORDS`]. The service checks
//! the depths when it compiles.

use core::cell::Cell;

use oer_portable_memory::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};
use oer_protocols_network_core::{Block, ConnectionOptions, Delivery, End, ReceivedText, Remote};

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

/// What an application tells the service.
pub(super) enum Up<'m, B, const SIZE: usize> {
    /// The seat is a server's, of the listener so numbered.
    Serves(u8),
    /// It wants a connection: the call's, or the next stranger's.
    Opens,
    /// The stream's next text.
    Text(Block<'m, B, SIZE>),
    /// A granted block that was not written.
    Unused(Block<'m, B, SIZE>),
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
        acknowledged: u64,
        delivery: Delivery,
    },
    Over,
}

/// Put `value` in the slot it has: see the module.
pub(super) fn put<T, const DEPTH: usize>(lane: &WakingSpscSender<'_, T, DEPTH>, value: T) {
    // Not refused: the depths are checked, and each value counted.
    if let Err(refused) = lane.try_send(value) {
        drop(refused);
    }
}

/// What the writer and its rooms say.
pub(super) struct Voice<'a, 'm, B, const SIZE: usize, const UP: usize> {
    pub(super) up: WakingSpscSender<'a, Up<'m, B, SIZE>, UP>,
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
    pub(super) call: WakingSpscSender<'a, Call, 1>,
    pub(super) voice: Voice<'a, 'm, B, SIZE, UP>,
    pub(super) grants: WakingSpscReceiver<'a, Grant<'m, B, SIZE>, UP>,
    pub(super) down: WakingSpscReceiver<'a, Down<'m, B, SIZE>, DOWN>,
    pub(super) read: WakingSpscSender<'a, Block<'m, B, SIZE>, READ>,
    pub(super) answers: WakingSpscReceiver<'a, Answer, ANSWERS>,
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
            put(&self.voice.up, Up::Left);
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
                Grant::Room(block) => put(&self.voice.up, Up::Unused(block)),
                Grant::Over => {}
                Grant::Rested if unread == Unread::Grants => return self.rests(),
                Grant::Rested => unread = Unread::Down,
                Grant::Gone => gone = true,
            }
        }
        while let Some(down) = self.down.try_receive() {
            match down {
                Down::Text(text) => put(&self.read, text.into_block()),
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

    /// Give every block in here to `home`: nobody reads these lanes any more.
    pub(super) fn empties(&self, mut home: impl FnMut(Block<'m, B, SIZE>)) {
        while let Some(grant) = self.grants.try_receive() {
            if let Grant::Room(block) = grant {
                home(block);
            }
        }
        while let Some(down) = self.down.try_receive() {
            if let Down::Text(text) = down {
                home(text.into_block());
            }
        }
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
    call: WakingSpscQueue<Call, 1>,
    up: WakingSpscQueue<Up<'m, B, SIZE>, UP>,
    grants: WakingSpscQueue<Grant<'m, B, SIZE>, UP>,
    down: WakingSpscQueue<Down<'m, B, SIZE>, DOWN>,
    read: WakingSpscQueue<Block<'m, B, SIZE>, READ>,
    answers: WakingSpscQueue<Answer, ANSWERS>,
    /// A dropped seat's last message, used once.
    last: WakingSpscQueue<SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>,
    /// Made when the lanes are split.
    application: Option<Side<'a, 'm, B, SIZE, UP, DOWN, READ>>,
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    StreamLanes<'_, '_, B, SIZE, UP, DOWN, READ>
{
    #[must_use]
    pub const fn new() -> Self {
        Self {
            call: WakingSpscQueue::new(),
            up: WakingSpscQueue::new(),
            grants: WakingSpscQueue::new(),
            down: WakingSpscQueue::new(),
            read: WakingSpscQueue::new(),
            answers: WakingSpscQueue::new(),
            last: WakingSpscQueue::new(),
            application: None,
        }
    }
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> Default
    for StreamLanes<'_, '_, B, SIZE, UP, DOWN, READ>
{
    fn default() -> Self {
        Self::new()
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
    pub(super) call: WakingSpscReceiver<'a, Call, 1>,
    pub(super) up: WakingSpscReceiver<'a, Up<'m, B, SIZE>, UP>,
    pub(super) read: WakingSpscReceiver<'a, Block<'m, B, SIZE>, READ>,
    pub(super) last: WakingSpscReceiver<'a, SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>,
}

/// The service's ends that speak. Whatever ends the service, a retirement or
/// a drop, each lane has its last word from this.
pub(super) struct Mouth<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize> {
    pub(super) grants: WakingSpscSender<'a, Grant<'m, B, SIZE>, UP>,
    pub(super) down: WakingSpscSender<'a, Down<'m, B, SIZE>, DOWN>,
    pub(super) answers: WakingSpscSender<'a, Answer, ANSWERS>,
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize> Drop
    for Mouth<'_, '_, B, SIZE, UP, DOWN>
{
    fn drop(&mut self) {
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
        read,
        answers,
        last,
        application,
    } = lanes;
    let (call_sender, call) = call.split();
    let (up_sender, up) = up.split();
    let (grants, grants_receiver) = grants.split();
    let (down, down_receiver) = down.split();
    let (read_sender, read) = read.split();
    let (answers, answers_receiver) = answers.split();
    let (last_sender, last) = last.split();
    let side = application.insert(Side {
        call: call_sender,
        voice: Voice {
            up: up_sender,
            speaks: Cell::new(Speaks::Stream),
        },
        grants: grants_receiver,
        down: down_receiver,
        read: read_sender,
        answers: answers_receiver,
        life: Life::Rests,
        heard: Heard::Stream,
        asked: Asked::Nothing,
    });
    (
        Seat::new(side, last_sender),
        Ears {
            call,
            up,
            read,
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
