//! A connection in an application's hands: its two halves, the rooms it
//! writes in and the texts it reads.

use core::pin::pin;

use embassy_futures::select::{Either, select};
use oer_portable_clock::Timer;
use oer_portable_memory::{WakingSpscReceiver, WakingSpscSender};
use oer_portable_time::Duration;
use oer_protocols_network_core::{Block, BlockTooShort, Delivery, End, ReceivedText, Remote};

use super::lanes::{
    ANSWERS, Answer, Asked, Down, Grant, Heard, Life, Side, Speaks, Up, Voice, put,
};
use super::seat::{NotOpened, ServiceGone};

/// An open connection, which its seat has until this is dropped. Dropped
/// before its end came, it is aborted, and its peer reset.
pub struct Connection<
    's,
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    side: &'s mut Side<'a, 'm, B, SIZE, UP, DOWN, READ>,
    remote: Remote,
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> Drop
    for Connection<'_, '_, '_, B, SIZE, UP, DOWN, READ>
{
    fn drop(&mut self) {
        self.side.leaves();
    }
}

impl<'s, 'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Connection<'s, 'a, 'm, B, SIZE, UP, DOWN, READ>
{
    pub(super) const fn new(
        side: &'s mut Side<'a, 'm, B, SIZE, UP, DOWN, READ>,
        remote: Remote,
    ) -> Self {
        Self { side, remote }
    }

    /// Wait until it is open.
    pub(super) async fn opens(self) -> Result<Self, NotOpened> {
        loop {
            match self.side.down.try_receive() {
                Some(Down::Opened(_)) => {
                    self.side.life = Life::Connected;
                    return Ok(self);
                }
                Some(Down::Refused(why)) => return Err(why),
                Some(Down::Gone) => {
                    self.side.life = Life::Gone;
                    return Err(NotOpened::Gone);
                }
                // No other word comes before a connection.
                Some(_) => {}
                None => self.side.down.ready().await,
            }
        }
    }

    /// Whom it is with.
    #[must_use]
    pub const fn remote(&self) -> Remote {
        self.remote
    }

    /// Its two halves, for a program that waits for both at once.
    pub fn halves(
        &mut self,
    ) -> (
        Writer<'_, 'a, 'm, B, SIZE, UP>,
        Reader<'_, 'a, 'm, B, SIZE, DOWN, READ>,
    ) {
        let Side {
            voice,
            grants,
            down,
            read,
            answers,
            heard,
            asked,
            ..
        } = &mut *self.side;
        (
            Writer {
                voice,
                grants,
                answers,
                asked,
            },
            Reader { down, read, heard },
        )
    }

    /// Finish our stream, and wait for the end: at most `within`, then it is
    /// aborted. The application reads no more: a text that is unread, or
    /// comes later, resets the peer, as it was lost (RFC 9293, 3.6.1,
    /// SHLD-3). Who wants the rest reads up to [`Said::Finished`] first.
    ///
    /// Dropped meanwhile, this drops the connection.
    ///
    /// # Errors
    /// [`ServiceGone`]: the end is not known.
    pub async fn close<T: Timer>(
        mut self,
        clock: &T,
        within: Duration,
    ) -> Result<End, ServiceGone> {
        let until = clock.now().saturating_add(within);
        let (mut writer, mut reader) = self.halves();
        writer.finish();
        {
            let mut patience = pin!(clock.wait_until(until));
            loop {
                match select(reader.received(), &mut patience).await {
                    Either::First(Said::Ended(end)) => return Ok(end),
                    Either::First(Said::Gone) => return Err(ServiceGone),
                    Either::First(Said::Finished) => {}
                    Either::First(Said::Text(_)) | Either::Second(()) => break,
                }
            }
        }
        writer.aborts();
        // The service's next turn has the end.
        loop {
            match reader.received().await {
                Said::Ended(end) => return Ok(end),
                Said::Gone => return Err(ServiceGone),
                Said::Finished | Said::Text(_) => {}
            }
        }
    }
}

/// The stream was finished, or the connection ended: nothing more is written.
/// [`Reader::received`] says how it ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Over;

/// What a peer has of what was written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Acknowledged {
    /// Octets: certain, whatever comes.
    pub octets: u64,
    /// Whether the rest fares as it should (RFC 9293, 3.8.3, SHLD-9).
    pub delivery: Delivery,
}

/// The half that writes.
pub struct Writer<'c, 'a, 'm, B, const SIZE: usize, const UP: usize> {
    voice: &'c Voice<'a, 'm, B, SIZE, UP>,
    grants: &'c mut WakingSpscReceiver<'a, Grant<'m, B, SIZE>, UP>,
    answers: &'c mut WakingSpscReceiver<'a, Answer, ANSWERS>,
    asked: &'c mut Asked,
}

impl<'c, 'a, 'm, B, const SIZE: usize, const UP: usize> Writer<'c, 'a, 'm, B, SIZE, UP> {
    /// A block to write in. The connection has its share of them from the
    /// start, so this waits only for its peer to acknowledge one, or for a
    /// room of its own to be sent or dropped. A dropped wait loses nothing.
    /// After the connection's end, what was granted before still comes first.
    ///
    /// # Errors
    /// [`Over`].
    pub async fn reserve(&mut self) -> Result<Room<'c, 'a, 'm, B, SIZE, UP>, Over> {
        loop {
            if self.voice.speaks.get() != Speaks::Stream {
                return Err(Over);
            }
            match self.grants.try_receive() {
                Some(Grant::Room(block)) => {
                    return Ok(Room {
                        voice: self.voice,
                        block: Some(block),
                    });
                }
                Some(Grant::Over | Grant::Rested | Grant::Gone) => {
                    self.voice.speaks.set(Speaks::Over);
                }
                None => self.grants.ready().await,
            }
        }
    }

    /// Ask how what was written fares: the service answers in its next turn.
    /// After a dropped wait the next one has that answer, whose count is as
    /// true, and no larger than it is now.
    ///
    /// # Errors
    /// [`Over`]: the connection's end says the count.
    pub async fn progress(&mut self) -> Result<Acknowledged, Over> {
        if self.voice.speaks.get() == Speaks::Over {
            return Err(Over);
        }
        if *self.asked == Asked::Nothing {
            *self.asked = Asked::Progress;
            put(&self.voice.up, Up::Asks);
        }
        loop {
            match self.answers.try_receive() {
                Some(Answer::Open {
                    acknowledged,
                    delivery,
                }) => {
                    *self.asked = Asked::Nothing;
                    return Ok(Acknowledged {
                        octets: acknowledged,
                        delivery,
                    });
                }
                Some(Answer::Over) => {
                    self.voice.speaks.set(Speaks::Over);
                    return Err(Over);
                }
                None => self.answers.ready().await,
            }
        }
    }

    /// Our stream ends after what was sent: the peer hears a FIN. Reading goes
    /// on. A second call is the first.
    pub fn finish(&mut self) {
        if self.voice.speaks.get() == Speaks::Stream {
            self.voice.speaks.set(Speaks::Finished);
            put(&self.voice.up, Up::Finishes);
        }
    }

    fn aborts(&mut self) {
        self.voice.speaks.set(Speaks::Over);
        put(&self.voice.up, Up::Aborts);
    }
}

/// Why a room was not sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsendable {
    /// Nothing was written in it.
    Empty,
    /// As [`Over`].
    Over,
}

/// A room that was not sent, back with its writer.
pub struct NotSent<'c, 'a, 'm, B, const SIZE: usize, const UP: usize> {
    pub reason: Unsendable,
    pub room: Room<'c, 'a, 'm, B, SIZE, UP>,
}

impl<B, const SIZE: usize, const UP: usize> core::fmt::Debug for NotSent<'_, '_, '_, B, SIZE, UP> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("NotSent")
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

/// A block of a connection's own, to write in. It knows its connection, so it
/// goes to no other. Dropped, it is the connection's to grant again.
pub struct Room<'c, 'a, 'm, B, const SIZE: usize, const UP: usize> {
    voice: &'c Voice<'a, 'm, B, SIZE, UP>,
    /// `None` only once it was sent or is dropped, which gives it away.
    block: Option<Block<'m, B, SIZE>>,
}

impl<B, const SIZE: usize, const UP: usize> Drop for Room<'_, '_, '_, B, SIZE, UP> {
    fn drop(&mut self) {
        if let Some(block) = self.block.take() {
            put(&self.voice.up, Up::Unused(block));
        }
    }
}

impl<'c, 'a, 'm, B, const SIZE: usize, const UP: usize> Room<'c, 'a, 'm, B, SIZE, UP> {
    /// Write `octets` in it, in place of what it holds.
    ///
    /// # Errors
    /// [`BlockTooShort`]: it holds what it held.
    pub fn fill(&mut self, octets: &[u8]) -> Result<(), BlockTooShort> {
        self.block.as_mut().ok_or(BlockTooShort)?.fill(octets)
    }

    /// All its space, to write in; [`Self::set_length`] says how much of it
    /// was written.
    pub fn space(&mut self) -> &mut [u8] {
        self.block
            .as_mut()
            .map_or(&mut [], |block| block.space().as_mut_slice())
    }

    /// It holds the first `length` octets of its space.
    ///
    /// # Errors
    /// [`BlockTooShort`].
    pub fn set_length(&mut self, length: usize) -> Result<(), BlockTooShort> {
        self.block.as_mut().ok_or(BlockTooShort)?.set_length(length)
    }

    /// What it holds goes next in the stream: the acceptance point. From here
    /// on it is the connection's, whose [`End`] says how many octets the peer
    /// has.
    ///
    /// # Errors
    /// [`NotSent`], with the room.
    pub fn send(mut self) -> Result<(), NotSent<'c, 'a, 'm, B, SIZE, UP>> {
        let empty = self
            .block
            .as_ref()
            .is_none_or(|block| block.octets().is_empty());
        let reason = match self.voice.speaks.get() {
            Speaks::Finished | Speaks::Over => Unsendable::Over,
            Speaks::Stream if empty => Unsendable::Empty,
            Speaks::Stream => {
                if let Some(block) = self.block.take() {
                    put(&self.voice.up, Up::Text(block));
                }
                return Ok(());
            }
        };
        Err(NotSent { reason, room: self })
    }
}

/// What the peer said.
pub enum Said<'c, 'a, 'm, B, const SIZE: usize, const READ: usize> {
    /// The next text of its stream.
    Text(Text<'c, 'a, 'm, B, SIZE, READ>),
    /// It closed its half: that was all of it. Ours goes on.
    Finished,
    /// The connection ended. Every later call answers the same. By
    /// [`Ending::Finished`](oer_protocols_network_core::Ending::Finished) both
    /// sides have all of the other's, and what the peer sent was received
    /// before this.
    Ended(End),
    /// As [`ServiceGone`]: how it ended is not known.
    Gone,
}

/// The half that reads.
pub struct Reader<'c, 'a, 'm, B, const SIZE: usize, const DOWN: usize, const READ: usize> {
    down: &'c mut WakingSpscReceiver<'a, Down<'m, B, SIZE>, DOWN>,
    read: &'c WakingSpscSender<'a, Block<'m, B, SIZE>, READ>,
    heard: &'c mut Heard,
}

impl<'c, 'a, 'm, B, const SIZE: usize, const DOWN: usize, const READ: usize>
    Reader<'c, 'a, 'm, B, SIZE, DOWN, READ>
{
    /// What the peer said next. A dropped wait loses nothing.
    pub async fn received(&mut self) -> Said<'c, 'a, 'm, B, SIZE, READ> {
        loop {
            match *self.heard {
                Heard::Stream => {}
                Heard::Ended(end) => return Said::Ended(end),
                Heard::Gone => return Said::Gone,
            }
            match self.down.try_receive() {
                Some(Down::Text(text)) => {
                    return Said::Text(Text {
                        read: self.read,
                        text: Some(text),
                    });
                }
                Some(Down::Finished) => return Said::Finished,
                Some(Down::Ended(end)) => *self.heard = Heard::Ended(end),
                Some(Down::Gone) => *self.heard = Heard::Gone,
                // Those come before a connection, and after it was left.
                Some(Down::Opened(_) | Down::Refused(_) | Down::Rested) => {}
                None => self.down.ready().await,
            }
        }
    }
}

/// A text the peer sent, in a block that is the connection's again once this
/// is dropped: its window then has room for as much.
pub struct Text<'c, 'a, 'm, B, const SIZE: usize, const READ: usize> {
    read: &'c WakingSpscSender<'a, Block<'m, B, SIZE>, READ>,
    /// `None` only inside `drop`, which gives it away.
    text: Option<ReceivedText<'m, B, SIZE>>,
}

impl<B, const SIZE: usize, const READ: usize> Drop for Text<'_, '_, '_, B, SIZE, READ> {
    fn drop(&mut self) {
        if let Some(text) = self.text.take() {
            put(self.read, text.into_block());
        }
    }
}

impl<B, const SIZE: usize, const READ: usize> Text<'_, '_, '_, B, SIZE, READ> {
    /// Its octets.
    #[must_use]
    pub fn octets(&self) -> &[u8] {
        self.text.as_ref().map_or(&[], ReceivedText::octets)
    }
}
