//! A seat: what an application has a connection by.

use crate::boundary::until;
use oer_protocols_network_core::{ConnectRefused, ConnectionOptions, End, Remote};

use super::connection::Connection;
use super::lanes::{Call, Life, ListenerNumber, Role, SideOf, Told, Wants};

/// The network ended, or its service was dropped: for this seat, for good.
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
/// lanes, and gives the service its side of them, which gives the seat again
/// ([`Service::take_seat`](crate::Service::take_seat)).
pub struct Seat<'a, 'm, B, const SIZE: usize> {
    /// `None` only inside `drop`, which gives it away.
    side: Option<SideOf<'a, 'm, B, SIZE>>,
}

impl<B, const SIZE: usize> Drop for Seat<'_, '_, B, SIZE> {
    fn drop(&mut self) {
        #[expect(
            clippy::disallowed_methods,
            reason = "its destructor gives the side away"
        )]
        if let Some(side) = self.side.take() {
            side.leaves();
            let lanes = side.voice.lanes;
            lanes.last.give(side);
        }
    }
}

impl<'a, 'm, B, const SIZE: usize> Seat<'a, 'm, B, SIZE> {
    pub(super) const fn new(side: SideOf<'a, 'm, B, SIZE>) -> Self {
        Self { side: Some(side) }
    }

    #[cfg(test)]
    pub(super) fn side_for_test(&mut self) -> &mut super::lanes::Side<'a, 'm, B, SIZE> {
        self.side.as_mut().unwrap()
    }

    /// The seat of an application that opens its connections itself.
    #[must_use]
    pub const fn client(self) -> Client<'a, 'm, B, SIZE> {
        Client { seat: self }
    }

    /// The seat of an application that takes strangers' connections, of the
    /// listener so numbered.
    pub(super) fn serves(self, listener: ListenerNumber) -> Server<'a, 'm, B, SIZE> {
        if let Some(side) = &self.side {
            side.voice.lanes.role.set(Role::Serves(listener));
        }
        Server { seat: self }
    }
}

/// An application's seat to open connections from.
pub struct Client<'a, 'm, B, const SIZE: usize> {
    seat: Seat<'a, 'm, B, SIZE>,
}

impl<'a, 'm, B, const SIZE: usize> Client<'a, 'm, B, SIZE> {
    /// Open a connection to `remote`, and wait until it is open. Dropped
    /// meanwhile, this drops the connection: what was begun is ended.
    ///
    /// # Errors
    /// [`NotOpened`].
    pub async fn connect(
        &mut self,
        remote: Remote,
        options: ConnectionOptions,
    ) -> Result<Connection<'_, 'a, 'm, B, SIZE>, NotOpened> {
        let Some(side) = &mut self.seat.side else {
            return Err(NotOpened::Gone);
        };
        // A connection that was forgotten, not dropped, ends here.
        side.leaves();
        if side.voice.lanes.is_gone() {
            return Err(NotOpened::Gone);
        }
        // From here on the connection is what is dropped.
        side.life = Life::Opens;
        let call = Call { remote, options };
        side.voice.lanes.says(Wants::Calls(call));
        let connection = Connection::new(side, remote);
        connection.opens().await
    }
}

/// An application's seat to take strangers' connections in.
pub struct Server<'a, 'm, B, const SIZE: usize> {
    seat: Seat<'a, 'm, B, SIZE>,
}

impl<'a, 'm, B, const SIZE: usize> Server<'a, 'm, B, SIZE> {
    /// The next stranger's connection. Dropped meanwhile, the asking stands:
    /// one that comes waits in this seat for the next call, or ends with the
    /// seat. The seats of a listener are served in the order they asked.
    ///
    /// It may have ended already: what its peer said before is there to read,
    /// and its end.
    ///
    /// # Errors
    /// [`ServiceGone`].
    pub async fn accept(&mut self) -> Result<Connection<'_, 'a, 'm, B, SIZE>, ServiceGone> {
        let Some(side) = &mut self.seat.side else {
            return Err(ServiceGone);
        };
        // As in `connect`; an asking that was dropped still stands.
        if side.life == Life::Connected {
            side.leaves();
        }
        let lanes = side.voice.lanes;
        if side.life == Life::Rests {
            if lanes.is_gone() {
                return Err(ServiceGone);
            }
            side.life = Life::Opens;
            lanes.says(Wants::Accepts);
        }
        let remote = until(&lanes.reader, || match lanes.told.get() {
            Told::Open { remote, .. } | Told::Ended { remote, .. } => Some(Ok(remote)),
            Told::Nothing | Told::Refused(_) => lanes.is_gone().then_some(Err(ServiceGone)),
        })
        .await?;
        side.life = Life::Connected;
        Ok(Connection::new(side, remote))
    }
}
