//! A connection in an application's hands: its two halves, the rooms it
//! writes in and the texts it reads.

use crate::boundary::{Bell, until};
use embassy_futures::select::{Either, select};
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;
use oer_protocols_network_core::{Block, BlockTooShort, Delivery, End, Remote, StreamLength};

use super::lanes::{Fares, Heard, Lanes, Life, Peer, Side, Speaks, Told, Voice, Wants};
use super::seat::{NotOpened, ServiceGone};

/// An open connection, which its seat has until this is dropped. Dropped
/// before its end came, it is aborted, and its peer reset.
pub struct Connection<'s, 'a, 'm, B, const SIZE: usize> {
    side: &'s mut Side<'a, 'm, B, SIZE>,
    remote: Remote,
}

impl<B, const SIZE: usize> Drop for Connection<'_, '_, '_, B, SIZE> {
    fn drop(&mut self) {
        self.side.leaves();
    }
}

impl<'s, 'a, 'm, B, const SIZE: usize> Connection<'s, 'a, 'm, B, SIZE> {
    pub(super) const fn new(side: &'s mut Side<'a, 'm, B, SIZE>, remote: Remote) -> Self {
        Self { side, remote }
    }

    /// Wait until it is open.
    pub(super) async fn opens(self) -> Result<Self, NotOpened> {
        let lanes = self.side.voice.lanes;
        until(&lanes.reader, || match lanes.told.get() {
            Told::Open { .. } | Told::Ended { .. } => Some(Ok(())),
            Told::Refused(why) => Some(Err(why)),
            Told::Nothing => lanes.is_gone().then_some(Err(NotOpened::Gone)),
        })
        .await?;
        self.side.life = Life::Connected;
        Ok(self)
    }

    /// Whom it is with.
    #[must_use]
    pub const fn remote(&self) -> Remote {
        self.remote
    }

    /// Its two halves, for a program that waits for both at once.
    #[optimize(speed)] pub fn halves(&mut self) -> (Writer<'_, 'a, 'm, B, SIZE>, Reader<'_, 'a, 'm, B, SIZE>) {
        let Side { voice, heard, .. } = &mut *self.side;
        let lanes = voice.lanes;
        (Writer { voice }, Reader { lanes, heard })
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
            pinned!(mut patience = clock.wait_until(until));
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
    pub octets: StreamLength,
    /// Whether the rest fares as it should (RFC 9293, 3.8.3, SHLD-9).
    pub delivery: Delivery,
}

/// The half that writes.
pub struct Writer<'c, 'a, 'm, B, const SIZE: usize> {
    voice: &'c Voice<'a, 'm, B, SIZE>,
}

impl<'c, 'a, 'm, B, const SIZE: usize> Writer<'c, 'a, 'm, B, SIZE> {
    /// A block to write in. The connection has its share of them from the
    /// start, so this waits only for its peer to acknowledge one, or for a
    /// room of its own to be sent or dropped. A dropped wait loses nothing.
    /// After the connection's end, what was granted before still comes first.
    ///
    /// # Errors
    /// [`Over`].
    #[optimize(speed)] pub async fn reserve(&mut self) -> Result<Room<'c, 'a, 'm, B, SIZE>, Over> {
        let voice = self.voice;
        if voice.speaks.get() != Speaks::Stream {
            return Err(Over);
        }
        until(&voice.lanes.writer, || match voice.lanes.grants.take() {
            Some(block) => Some(Ok(Room {
                block,
                granted: Granted(voice),
            })),
            None => voice.is_over().then_some(Err(Over)),
        })
        .await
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
        let voice = self.voice;
        voice.lanes.asks();
        until(&voice.lanes.writer, || match voice.lanes.fares.get() {
            Fares::Told(acknowledged) => {
                voice.lanes.fares.set(Fares::Untold);
                Some(Ok(acknowledged))
            }
            Fares::Untold | Fares::Asked => voice.is_over().then_some(Err(Over)),
        })
        .await
    }

    /// Our stream ends after what was sent: the peer hears a FIN. Reading goes
    /// on. A second call is the first.
    pub fn finish(&mut self) {
        if self.voice.speaks.get() == Speaks::Stream {
            self.voice.speaks.set(Speaks::Finished);
            self.voice.lanes.says(Wants::Finishes);
        }
    }

    fn aborts(&mut self) {
        self.voice.speaks.set(Speaks::Over);
        self.voice.lanes.says(Wants::Aborts);
    }
}

impl<B, const SIZE: usize> Voice<'_, '_, B, SIZE> {
    /// Whether nothing written goes any more, as its writer knows from here on.
    fn is_over(&self) -> bool {
        let over = self.lanes.is_over();
        if over {
            self.speaks.set(Speaks::Over);
        }
        over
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
pub struct NotSent<'c, 'a, 'm, B, const SIZE: usize> {
    pub reason: Unsendable,
    pub room: Room<'c, 'a, 'm, B, SIZE>,
}

impl<B, const SIZE: usize> core::fmt::Debug for NotSent<'_, '_, '_, B, SIZE> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("NotSent")
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

/// A block of a connection's own, to write in. It knows its connection, so it
/// goes to no other. Dropped, it is the connection's to grant again.
pub struct Room<'c, 'a, 'm, B, const SIZE: usize> {
    block: Block<'m, B, SIZE>,
    /// After `block`: fields drop in order, so the block is home first.
    granted: Granted<'c, 'a, 'm, B, SIZE>,
}

/// One of the seat's granted blocks is with its application: it says so when that is over, however
/// it is.
struct Granted<'c, 'a, 'm, B, const SIZE: usize>(&'c Voice<'a, 'm, B, SIZE>);

impl<B, const SIZE: usize> Drop for Granted<'_, '_, '_, B, SIZE> {
    #[optimize(speed)] fn drop(&mut self) {
        self.0.lanes.rooms.ring();
    }
}

impl<'c, 'a, 'm, B, const SIZE: usize> Room<'c, 'a, 'm, B, SIZE> {
    /// Write `octets` in it, in place of what it holds.
    ///
    /// # Errors
    /// [`BlockTooShort`]: it holds what it held.
    pub fn fill(&mut self, octets: &[u8]) -> Result<(), BlockTooShort> {
        self.block.fill(octets)
    }

    /// All its space, to write in; [`Self::set_length`] says how much of it
    /// was written.
    pub fn space(&mut self) -> &mut [u8] {
        self.block.space()
    }

    /// It holds the first `length` octets of its space.
    ///
    /// # Errors
    /// [`BlockTooShort`].
    #[optimize(speed)] pub fn set_length(&mut self, length: usize) -> Result<(), BlockTooShort> {
        self.block.set_length(length)
    }

    /// What it holds goes next in the stream: the acceptance point. From here
    /// on it is the connection's, whose [`End`] says how many octets the peer
    /// has.
    ///
    /// # Errors
    /// [`NotSent`], with the room.
    #[optimize(speed)] pub fn send(self) -> Result<(), NotSent<'c, 'a, 'm, B, SIZE>> {
        let voice = self.granted.0;
        let reason = match voice.speaks.get() {
            Speaks::Finished | Speaks::Over => Unsendable::Over,
            Speaks::Stream if self.block.octets().is_empty() => Unsendable::Empty,
            Speaks::Stream => {
                // The service counts it in the stream before it hears that it is no room.
                voice.lanes.sends(self.block);
                return Ok(());
            }
        };
        Err(NotSent { reason, room: self })
    }
}

/// What the peer said.
pub enum Said<'a, 'm, B, const SIZE: usize> {
    /// The next text of its stream.
    Text(Text<'a, 'm, B, SIZE>),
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
pub struct Reader<'c, 'a, 'm, B, const SIZE: usize> {
    lanes: &'a Lanes<'a, 'm, B, SIZE>,
    heard: &'c mut Heard,
}

impl<'a, 'm, B, const SIZE: usize> Reader<'_, 'a, 'm, B, SIZE> {
    /// What the peer said next. A dropped wait loses nothing.
    #[optimize(speed)] pub async fn received(&mut self) -> Said<'a, 'm, B, SIZE> {
        let Self { lanes, heard } = self;
        until(&lanes.reader, || {
            if let Some(block) = lanes.received.take() {
                return Some(Said::Text(Text {
                    block,
                    _reading: Reading(&lanes.read),
                }));
            }
            match lanes.told.get() {
                Told::Open {
                    peer: Peer::Closed, ..
                }
                | Told::Ended {
                    peer: Peer::Closed, ..
                } if **heard == Heard::Stream => {
                    **heard = Heard::Finished;
                    Some(Said::Finished)
                }
                Told::Ended { end, .. } => Some(Said::Ended(end)),
                Told::Nothing | Told::Refused(_) | Told::Open { .. } => {
                    lanes.is_gone().then_some(Said::Gone)
                }
            }
        })
        .await
    }
}

/// A text the peer sent, in a block that is the connection's again once this
/// is dropped: its window then has room for as much.
pub struct Text<'a, 'm, B, const SIZE: usize> {
    block: Block<'m, B, SIZE>,
    /// After `block`: fields drop in order, so the block is home first.
    _reading: Reading<'a>,
}

/// One of the seat's texts is with its application: it says so when that is over.
struct Reading<'a>(&'a Bell);

impl Drop for Reading<'_> {
    #[optimize(speed)] fn drop(&mut self) {
        self.0.ring();
    }
}

impl<B, const SIZE: usize> Text<'_, '_, B, SIZE> {
    /// Its octets.
    #[must_use]
    #[optimize(speed)] pub fn octets(&self) -> &[u8] {
        self.block.octets()
    }
}
