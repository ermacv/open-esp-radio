//! Which socket hears which group of hosts.
//!
//! SOURCE: RFC 1112, 7: a host has for each of its interfaces a list of the groups that are heard there, and a datagram
//! to a group goes to all who joined it. A port has one socket here, so a datagram has one who hears it.

use oer_portable_values_bounded::RowIndex;
use oer_protocols_ieee802_wire::GroupAddress;
use oer_protocols_network_wire::address::Ipv4Group;

use crate::block::CoreBrand;
use crate::tcp::noted::Has;

use sealed::Hears as _;

/// The place of one socket's membership in one group. Two sockets that hear one group take two.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Place(Membership);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Membership {
    #[default]
    Free,
    Of {
        group: Ipv4Group,
        socket: RowIndex,
    },
}

/// The places of a network's memberships, `N` of them: who composes the network says how many.
#[derive(Debug)]
pub struct MembershipStorage<const N: usize>([Place; N]);

impl<const N: usize> MembershipStorage<N> {
    #[must_use]
    pub const fn new() -> Self {
        Self([Place(Membership::Free); N])
    }

    pub const fn places(&mut self) -> MembershipPlaces<'_> {
        MembershipPlaces(&mut self.0)
    }
}

impl<const N: usize> Default for MembershipStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The places of a [`MembershipStorage`], for a network's life.
#[derive(Debug)]
pub struct MembershipPlaces<'m>(&'m mut [Place]);

/// A core whose sockets hear no group.
#[derive(Clone, Copy, Debug)]
pub struct NoGroups;

/// Whether the sockets of a core hear groups: [`NoGroups`], with none of the code for it, or the [`Memberships`] that
/// [`CoreBrand::with_groups`] gives it.
pub trait Hears: sealed::Hears {}

impl Hears for NoGroups {}
impl Hears for Memberships<'_> {}

impl<B, N> CoreBrand<B, N> {
    /// The right to a core whose sockets hear groups, and keep their memberships in `places`.
    pub fn with_groups(self, places: MembershipPlaces<'_>) -> CoreBrand<B, N, Memberships<'_>> {
        let Self {
            brand,
            serial,
            names,
            groups: NoGroups,
        } = self;
        CoreBrand {
            brand,
            serial,
            names,
            groups: Memberships::of(places),
        }
    }
}

/// The groups that the sockets of a core hear.
#[derive(Debug)]
pub struct Memberships<'m>(&'m mut [Place]);

/// No place is free.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Full;

impl<'m> Memberships<'m> {
    fn of(MembershipPlaces(places): MembershipPlaces<'m>) -> Self {
        let mut made = Self(places);
        made.forget();
        made
    }

    /// Each group that is heard, with who hears it.
    fn heard(&self) -> impl Iterator<Item = (Ipv4Group, RowIndex)> {
        self.0
            .iter()
            .filter_map(|Place(membership)| match membership {
                Membership::Of { group, socket } => Some((*group, *socket)),
                Membership::Free => None,
            })
    }

    /// `socket` hears `group` from here on, if it did not before.
    ///
    /// # Errors
    /// [`Full`]: nothing changed.
    pub(crate) fn join(&mut self, socket: RowIndex, group: Ipv4Group) -> Result<(), Full> {
        if self.heard().any(|heard| heard == (group, socket)) {
            return Ok(());
        }
        let free = Place(Membership::Free);
        let place = self.0.iter_mut().find(|place| **place == free);
        *place.ok_or(Full)? = Place(Membership::Of { group, socket });
        Ok(())
    }

    /// `socket` hears `group` no more.
    pub(crate) fn leave(&mut self, socket: RowIndex, group: Ipv4Group) {
        let of_it = Place(Membership::Of { group, socket });
        for place in self.0.iter_mut().filter(|place| **place == of_it) {
            *place = Place(Membership::Free);
        }
    }
}

pub(crate) mod sealed {
    use super::{GroupAddress, Has, Ipv4Group, Membership, Memberships, NoGroups, Place, RowIndex};

    /// What the core asks of them. The names in it are public in private modules, so nobody outside this crate can call
    /// it.
    pub trait Hears {
        /// Nobody is in a group from here on.
        fn forget(&mut self);
        /// `socket` is closed: it hears no group.
        fn leave_all(&mut self, closed: RowIndex);
        fn hears(&self, socket: RowIndex, group: Ipv4Group) -> Has;
        /// Whether somebody hears `heard`.
        fn any_hears(&self, heard: Ipv4Group) -> Has;
        /// Whether a frame to `station` may be for a group that is heard: 32 groups have one such address (RFC 1112, 6.4),
        /// so the datagram in it says which it is.
        fn listens_at(&self, station: GroupAddress) -> Has;
    }

    fn something<T>(mut found: impl Iterator<Item = T>) -> Has {
        found.next().map_or(Has::Nothing, |_| Has::Something)
    }

    impl Hears for NoGroups {
        fn forget(&mut self) {}
        fn leave_all(&mut self, _: RowIndex) {}
        fn hears(&self, _: RowIndex, _: Ipv4Group) -> Has {
            Has::Nothing
        }
        fn any_hears(&self, _: Ipv4Group) -> Has {
            Has::Nothing
        }
        fn listens_at(&self, _: GroupAddress) -> Has {
            Has::Nothing
        }
    }

    impl Hears for Memberships<'_> {
        fn forget(&mut self) {
            self.0.fill(Place(Membership::Free));
        }

        fn leave_all(&mut self, closed: RowIndex) {
            for Place(membership) in &mut *self.0 {
                if matches!(membership, Membership::Of { socket, .. } if *socket == closed) {
                    *membership = Membership::Free;
                }
            }
        }

        fn hears(&self, socket: RowIndex, group: Ipv4Group) -> Has {
            something(self.heard().filter(|heard| *heard == (group, socket)))
        }

        fn any_hears(&self, heard: Ipv4Group) -> Has {
            something(self.heard().filter(|(group, _)| *group == heard))
        }

        fn listens_at(&self, station: GroupAddress) -> Has {
            something(self.heard().filter(|(group, _)| group.station() == station))
        }
    }
}
