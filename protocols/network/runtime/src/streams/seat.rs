//! A seat: what an application has a connection by.

use crate::boundary::{Sender, put};
use oer_protocols_network_core::{ConnectRefused, ConnectionOptions, End, Remote};

use super::connection::Connection;
use super::lanes::{Call, Down, Life, Side, SideOf, Unread, Up};

/// The service ended: it was retired, or dropped. For good.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServiceGone;

/// Why a client has no connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotOpened {
    /// Nothing was sent.
    Refused(ConnectRefused),
    /// It ended before it opened.
    Ended(End),
    /// As [`ServiceGone`].
    Gone,
}

/// A seat of a service, before it is a client's or a server's: the
/// application's end of its lanes. It has one connection at a time.
///
/// Dropped, it leaves what it has, a connection or the asking for one, lets go what is in its
/// lanes, and gives the service its side of them.
pub struct Seat<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
{
    /// `None` only inside `drop`, which gives it away.
    side: Option<SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>>,
    last: Sender<'a, SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>,
}

impl<B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize> Drop
    for Seat<'_, '_, B, SIZE, UP, DOWN, READ>
{
    fn drop(&mut self) {
        if let Some(side) = self.side.take() {
            side.leaves();
            side.empties();
            put(&self.last, side);
        }
    }
}

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Seat<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    pub(super) const fn new(
        side: SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>,
        last: Sender<'a, SideOf<'a, 'm, B, SIZE, UP, DOWN, READ>, 1>,
    ) -> Self {
        Self {
            side: Some(side),
            last,
        }
    }

    #[cfg(test)]
    pub(super) fn side_for_test(&mut self) -> &mut Side<'a, 'm, B, SIZE, UP, DOWN, READ> {
        self.side.as_mut().unwrap()
    }

    /// The seat of an application that opens its connections itself.
    #[must_use]
    pub const fn client(self) -> Client<'a, 'm, B, SIZE, UP, DOWN, READ> {
        Client { seat: self }
    }

    /// The seat of an application that takes strangers' connections, of the
    /// listener so numbered.
    pub(super) fn serves(self, listener: u8) -> Server<'a, 'm, B, SIZE, UP, DOWN, READ> {
        if let Some(side) = &self.side {
            side.voice.says(Up::Serves(listener));
        }
        Server { seat: self }
    }
}

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Side<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    /// Wait until nothing of the last connection is in the lanes.
    async fn rest(&mut self) -> Result<(), ServiceGone> {
        loop {
            self.clears();
            match self.life {
                Life::Leaves(Unread::Both | Unread::Grants) => self.grants.ready().await,
                Life::Leaves(Unread::Down) => self.down.ready().await,
                Life::Gone => return Err(ServiceGone),
                Life::Rests | Life::Opens | Life::Connected => return Ok(()),
            }
        }
    }
}

/// An application's seat to open connections from.
pub struct Client<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    seat: Seat<'a, 'm, B, SIZE, UP, DOWN, READ>,
}

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Client<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    /// Open a connection to `remote`, and wait until it is open. Dropped
    /// meanwhile, this drops the connection: what was begun is ended.
    ///
    /// # Errors
    /// [`NotOpened`].
    pub async fn connect(
        &mut self,
        remote: Remote,
        options: ConnectionOptions,
    ) -> Result<Connection<'_, 'a, 'm, B, SIZE, UP, DOWN, READ>, NotOpened> {
        let Some(side) = &mut self.seat.side else {
            return Err(NotOpened::Gone);
        };
        // A connection that was forgotten, not dropped, ends here.
        side.leaves();
        side.rest().await.map_err(|ServiceGone| NotOpened::Gone)?;
        // From here on the connection is what is dropped.
        side.life = Life::Opens;
        put(&side.call, Call { remote, options });
        side.voice.says(Up::Opens);
        let connection = Connection::new(side, remote);
        connection.opens().await
    }
}

/// An application's seat to take strangers' connections in.
pub struct Server<
    'a,
    'm,
    B,
    const SIZE: usize,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
> {
    seat: Seat<'a, 'm, B, SIZE, UP, DOWN, READ>,
}

impl<'a, 'm, B, const SIZE: usize, const UP: usize, const DOWN: usize, const READ: usize>
    Server<'a, 'm, B, SIZE, UP, DOWN, READ>
{
    /// The next stranger's connection. Dropped meanwhile, the asking stands:
    /// one that comes waits in this seat for the next call, or ends with the
    /// seat. The seats of a listener are served in the order they asked.
    ///
    /// It may have ended already: what its peer said before is there to read,
    /// and its end.
    ///
    /// # Errors
    /// [`ServiceGone`].
    pub async fn accept(
        &mut self,
    ) -> Result<Connection<'_, 'a, 'm, B, SIZE, UP, DOWN, READ>, ServiceGone> {
        let Some(side) = &mut self.seat.side else {
            return Err(ServiceGone);
        };
        // As in `connect`; an asking that was dropped still stands.
        if side.life == Life::Connected {
            side.leaves();
        }
        side.rest().await?;
        if side.life == Life::Rests {
            side.life = Life::Opens;
            side.voice.says(Up::Opens);
        }
        loop {
            match side.down.try_receive() {
                Some(Down::Opened(remote)) => {
                    side.life = Life::Connected;
                    return Ok(Connection::new(side, remote));
                }
                Some(Down::Gone) => {
                    side.life = Life::Gone;
                    return Err(ServiceGone);
                }
                // No other word comes before a connection.
                Some(_) => {}
                None => side.down.ready().await,
            }
        }
    }
}
