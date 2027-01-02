//! The groups of hosts that the sockets hear, and how far what they send to one goes.

use core::num::NonZeroU8;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};

use crate::dhcp::server::Serves;
use crate::dns::Looks;
use crate::groups::Hears;
use crate::groups::{Full, Memberships};
use crate::tcp::table::Streams;

use super::Core;
use super::sockets::{SocketId, StaleSocket};

/// How many routers a datagram passes at the most, and one more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeToLive(NonZeroU8);

impl TimeToLive {
    /// Not past this network: what a datagram to a group has where nobody says otherwise. SOURCE: RFC 1112, 6.1.
    pub const THIS_NETWORK: Self = Self(NonZeroU8::MIN);
    /// What a datagram to a host has where nobody says otherwise. SOURCE: RFC 1122, 3.2.1.7.
    pub const OF_A_HOST: Self = Self(NonZeroU8::MIN.saturating_add(63));
    /// The longest: with it a receiver tells that no router passed the datagram on. SOURCE: RFC 6762, 11.
    pub const MOST: Self = Self(NonZeroU8::MAX);

    /// `None` for zero, by which nothing leaves the host (RFC 1112, 4).
    #[must_use]
    pub const fn new(routers: u8) -> Option<Self> {
        match NonZeroU8::new(routers) {
            Some(most) => Some(Self(most)),
            None => None,
        }
    }

    pub(super) const fn get(self) -> u8 {
        self.0.get()
    }
}

/// Why a socket does not hear a group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinRefused {
    /// The socket is closed: a final refusal.
    Stale,
    /// Every place for a membership is taken, until a socket leaves a group or closes. How many there are is the
    /// composition's number.
    Full,
}

/// Whose a frame without one neighbor is: `remote`'s, a group, or everybody's.
pub(super) fn station_of_all(remote: Ipv4Address) -> Eui48 {
    Ipv4Group::new(remote).map_or(Eui48::BROADCAST, |group| group.station().get())
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, Memberships<'m>>
{
    /// `socket` hears what is sent to `group` and its port from here on, until it leaves or closes. Once more is the same
    /// as once.
    ///
    /// # Errors
    /// [`JoinRefused`]: nothing changed.
    pub fn join_group(
        &mut self,
        socket: &SocketId<B>,
        group: Ipv4Group,
    ) -> Result<(), JoinRefused> {
        self.open_of(socket)
            .map_err(|StaleSocket| JoinRefused::Stale)?;
        self.groups
            .join(socket.index, group, &mut self.serial)
            .map_err(|Full| JoinRefused::Full)
    }

    /// `socket` hears `group` no more. What it has of it already stays its own.
    ///
    /// # Errors
    /// [`StaleSocket`]: a final refusal.
    pub fn leave_group(
        &mut self,
        socket: &SocketId<B>,
        group: Ipv4Group,
    ) -> Result<(), StaleSocket> {
        self.open_of(socket)?;
        self.groups.leave(socket.index, group, &mut self.serial);
        Ok(())
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// What `socket` sends to one host or to everybody from here on lives for `time`: [`TimeToLive::OF_A_HOST`] until this
    /// is called (RFC 1122, 4.1.4).
    ///
    /// # Errors
    /// [`StaleSocket`]: a final refusal.
    pub fn to_hosts_within(
        &mut self,
        socket: &SocketId<B>,
        time: TimeToLive,
    ) -> Result<(), StaleSocket> {
        let open = self.open_of(socket)?;
        open.to_hosts = time;
        // The headers that it has ready say the time of before.
        open.remembered.forget();
        Ok(())
    }

    /// What `socket` sends to a group from here on lives for `time`: [`TimeToLive::THIS_NETWORK`] until this is called.
    /// What it sends to one host is not changed.
    ///
    /// # Errors
    /// [`StaleSocket`]: a final refusal.
    pub fn to_groups_within(
        &mut self,
        socket: &SocketId<B>,
        time: TimeToLive,
    ) -> Result<(), StaleSocket> {
        let open = self.open_of(socket)?;
        open.to_groups = time;
        // The headers that it has ready say the time of before.
        open.remembered.forget();
        Ok(())
    }
}
