//! Who the clients of an access point of ours are, as its application is told ([`AccessPointTold`]): a table of the
//! composition's size that lies where its reader has it.
//!
//! [`AccessPointTold`]: crate::access_point::AccessPointTold

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_wire::security::LinkSecurity;

/// A client that is authorized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientStands {
    pub address: IndividualAddress,
    /// By what it joined.
    pub security: LinkSecurity,
    /// Since when, of its last association.
    pub since: Instant,
}

/// A place of the table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    Free,
    Of(ClientStands),
}

/// The clients of the network that runs.
#[derive(Debug, Eq, PartialEq)]
pub struct Clients<const CLIENTS: usize> {
    /// A client's own place, as long as it is one.
    places: [Place; CLIENTS],
    joined: u32,
    left: u32,
}

impl<const CLIENTS: usize> Clients<CLIENTS> {
    /// Nobody. A function, for as a constant it is copied from one.
    pub const fn nobody() -> Self {
        Self {
            places: [Place::Free; CLIENTS],
            joined: 0,
            left: 0,
        }
    }

    /// Those that are there.
    pub fn iter(&self) -> impl Iterator<Item = &ClientStands> {
        self.places.iter().filter_map(|place| match place {
            Place::Free => None,
            Place::Of(client) => Some(client),
        })
    }

    /// How many associations came to a client, and how many clients went, since the table was empty: who read it
    /// before sees by these that somebody came and went meanwhile. Each count goes round.
    pub const fn passed(&self) -> (u32, u32) {
        (self.joined, self.left)
    }

    /// `client` is authorized in the place `at`. One that did not leave has its new association there.
    pub fn joins(&mut self, at: Index<CLIENTS>, client: ClientStands) {
        *at.slot(&mut self.places) = Place::Of(client);
        self.joined = self.joined.wrapping_add(1);
    }

    /// The one in the place `at` left. An associated client that was never authorized has none.
    pub fn leaves(&mut self, at: Index<CLIENTS>) {
        let place = at.slot(&mut self.places);
        if let Place::Of(_) = place {
            *place = Place::Free;
            self.left = self.left.wrapping_add(1);
        }
    }

    /// The network is over, and everybody went with it. Whether anybody was there.
    pub fn go(&mut self) -> Went {
        let before = self.left;
        for at in Index::<CLIENTS>::array() {
            self.leaves(at);
        }
        if before == self.left {
            Went::Nobody
        } else {
            Went::Somebody
        }
    }

    /// Write the same into `place`, a client's place after another: its reader keeps it while this one changes.
    pub fn write_to(&self, place: &mut Self) {
        for (to, from) in place.places.iter_mut().zip(&self.places) {
            *to = *from;
        }
        (place.joined, place.left) = (self.joined, self.left);
    }
}

/// Whether a network that is over had a client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Went {
    Nobody,
    Somebody,
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee802_wire::Eui48;

    fn client(last: u8) -> ClientStands {
        ClientStands {
            address: IndividualAddress::new(Eui48::new([2, 0, 0, 0, 1, last])).unwrap(),
            security: LinkSecurity::Open,
            since: Instant::from_micros(last.into()),
        }
    }

    #[test]
    fn a_table_says_who_is_there_and_that_somebody_passed() {
        let mut clients = Clients::<3>::nobody();
        let [first, second, _] = Index::<3>::array();
        clients.joins(first, client(1));
        clients.joins(second, client(2));
        // Its new association is a second one of the same client.
        clients.joins(first, client(1));
        assert!(clients.iter().eq([&client(1), &client(2)]));
        clients.leaves(first);
        clients.leaves(first);
        assert_eq!(clients.passed(), (3, 1), "who is gone does not leave again");
        let mut read = Clients::nobody();
        clients.write_to(&mut read);
        assert_eq!(clients.go(), Went::Somebody);
        assert_eq!(clients.go(), Went::Nobody);
        assert!(read.iter().eq([&client(2)]), "the reader's own");
        assert_eq!((clients.iter().count(), clients.passed()), (0, (3, 2)));
    }
}
