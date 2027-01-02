//! Which socket hears which group of hosts.
//!
//! SOURCE: RFC 1112, 7: a host has for each of its interfaces a list of the groups that are heard there, and a datagram
//! to a group goes to all who joined it. A port has one socket here, so a datagram has one who hears it.

use oer_portable_values_bounded::RowIndex;
use oer_protocols_ieee802_wire::GroupAddress;
use oer_protocols_network_wire::address::Ipv4Group;

/// The place of one socket's membership in one group: who composes a network says how many it has. Two sockets that hear
/// one group take two.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MembershipPlace(Membership);

/// `Free` is a zero octet, so the boot's zeroes are a place.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
enum Membership {
    #[default]
    Free = 0,
    Of {
        group: Ipv4Group,
        socket: RowIndex,
    } = 1,
}

impl MembershipPlace {
    pub const FREE: Self = Self(Membership::Free);
}

/// The groups that the sockets of a core hear.
#[derive(Debug, Default)]
pub(crate) struct Memberships<'m>(&'m mut [MembershipPlace]);

/// No place is free.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Full;

impl<'m> Memberships<'m> {
    /// Those in `places`, where nobody is in a group yet.
    pub(crate) fn of(places: &'m mut [MembershipPlace]) -> Self {
        let mut made = Self(places);
        made.forget();
        made
    }

    /// Nobody is in a group from here on.
    pub(crate) fn forget(&mut self) {
        self.0.fill(MembershipPlace::FREE);
    }

    /// `socket` hears `group` from here on, if it did not before.
    ///
    /// # Errors
    /// [`Full`]: nothing changed.
    pub(crate) fn join(&mut self, socket: RowIndex, group: Ipv4Group) -> Result<(), Full> {
        if self.hears(socket, group) {
            return Ok(());
        }
        let free = self
            .0
            .iter_mut()
            .find(|place| **place == MembershipPlace::FREE);
        *free.ok_or(Full)? = MembershipPlace(Membership::Of { group, socket });
        Ok(())
    }

    /// `socket` hears `group` no more.
    pub(crate) fn leave(&mut self, socket: RowIndex, group: Ipv4Group) {
        let of_it = MembershipPlace(Membership::Of { group, socket });
        for place in self.0.iter_mut().filter(|place| **place == of_it) {
            *place = MembershipPlace::FREE;
        }
    }

    /// `socket` is closed: it hears no group.
    pub(crate) fn leave_all(&mut self, closed: RowIndex) {
        for place in &mut *self.0 {
            if matches!(place.0, Membership::Of { socket, .. } if socket == closed) {
                *place = MembershipPlace::FREE;
            }
        }
    }

    pub(crate) fn hears(&self, socket: RowIndex, group: Ipv4Group) -> bool {
        self.0
            .contains(&MembershipPlace(Membership::Of { group, socket }))
    }

    /// Whether somebody hears `heard`.
    pub(crate) fn any_hears(&self, heard: Ipv4Group) -> bool {
        self.0
            .iter()
            .any(|place| matches!(place.0, Membership::Of { group, .. } if group == heard))
    }

    /// Whether a frame to `station` may be for a group that somebody hears: 32 groups have one such address (RFC 1112,
    /// 6.4), so the datagram in it says which it is.
    pub(crate) fn listens_at(&self, station: GroupAddress) -> bool {
        self.0.iter().any(
            |place| matches!(place.0, Membership::Of { group, .. } if group.station() == station),
        )
    }
}
