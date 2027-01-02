//! IPv4 and IPv6 addresses.
//!
//! An address is a field's octets, whatever they are: which addresses a host
//! may have is its stack's decision.
//!
//! SOURCE: RFC 791, 3.2 (Addressing); RFC 4291, 2 (IPv6 Addressing).

use oer_portable_values_wire::{Error, Reader};
use oer_protocols_ieee802_wire::GroupAddress;

/// An IPv4 address.
///
/// Octets are no address until they are named one:
///
/// ```compile_fail,E0308
/// use oer_protocols_network_wire::address::Ipv4Address;
/// let address: Ipv4Address = [192, 0, 2, 1];
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct Ipv4Address([u8; Self::LEN]);

oer_portable_values_wire::bitfield! {
    /// An IPv4 address as the number its network and host bits are counted
    /// in, the most significant first.
    /// SOURCE: RFC 791, 2.3 (Function Description, Addressing).
    struct Ipv4Number[4] (big) {
        value, with_value: {u32} = 0..32;
    }
}

impl Ipv4Address {
    /// The octets of an address.
    pub const LEN: usize = 4;
    /// This host on this network, before it has an address.
    ///
    /// SOURCE: RFC 1122, 3.2.1.3 (a).
    pub const UNSPECIFIED: Self = Self([0; Self::LEN]);
    /// The limited broadcast address.
    ///
    /// SOURCE: RFC 1122, 3.2.1.3 (c).
    pub const BROADCAST: Self = Self([0xff; Self::LEN]);

    /// The address these octets hold, in transmission order.
    pub const fn new(octets: [u8; Self::LEN]) -> Self {
        Self(octets)
    }

    /// Its octets, in transmission order.
    pub const fn octets(self) -> [u8; Self::LEN] {
        self.0
    }

    /// Its octets where they lie, in transmission order.
    pub const fn as_octets(&self) -> &[u8; Self::LEN] {
        &self.0
    }

    /// The number a prefix or a mask is counted in.
    pub const fn bits(self) -> u32 {
        Ipv4Number::from_bytes(self.0).value()
    }

    /// The address of this number.
    pub const fn from_bits(bits: u32) -> Self {
        Self(
            Ipv4Number::from_bytes([0; Self::LEN])
                .with_value(bits)
                .to_bytes(),
        )
    }

    /// Read the next address of `reader`.
    ///
    /// # Errors
    /// [`Error`]: fewer octets are left, and none is taken.
    pub fn read(reader: &mut Reader<'_>) -> Result<Self, Error> {
        reader.read().map(Self)
    }
}

/// The IPv4 address of a group of hosts.
///
/// SOURCE: RFC 1112, 4: 224.0.0.0 to 239.255.255.255, whose first four bits are 1110.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Ipv4Group(Ipv4Address);

oer_portable_values_wire::bitfield! {
    /// What tells a group, and what of it its station address has.
    /// SOURCE: RFC 1112, 4 and 6.4.
    struct GroupNumber[4] (big) {
        /// The high seven of the 23 bits that the station address has; two whole octets follow them.
        second, with_second: (u8) = 16..23;
        class, with_class: (u8) = 28..32;
    }
}

impl Ipv4Group {
    /// Every host hears it, and nobody tells of it. SOURCE: RFC 1112, 4; RFC 9776, 5.
    pub const ALL_HOSTS: Self = Self(Ipv4Address([224, 0, 0, 1]));
    /// The routers: a leave of IGMP's version 2 is for them. SOURCE: RFC 2236, 3.
    pub const ALL_ROUTERS: Self = Self(Ipv4Address([224, 0, 0, 2]));
    /// Every host of multicast DNS. SOURCE: RFC 6762, 3.
    pub const MULTICAST_DNS: Self = Self(Ipv4Address([224, 0, 0, 251]));
    /// Those who hear the reports of IGMP's version 3. SOURCE: RFC 9776, 4.2.15.
    pub const REPORTED_TO: Self = Self(Ipv4Address([224, 0, 0, 22]));

    /// `None`: `address` is no group's.
    pub const fn new(address: Ipv4Address) -> Option<Self> {
        match GroupNumber::from_bytes(address.0).class().get() {
            0b1110 => Some(Self(address)),
            _ => None,
        }
    }

    pub const fn address(self) -> Ipv4Address {
        self.0
    }

    /// The station address that a frame to this group has: 01-00-5E and the low 23 bits. 32 groups have the same.
    ///
    /// SOURCE: RFC 1112, 6.4.
    pub const fn station(self) -> GroupAddress {
        let second = GroupNumber::from_bytes(self.0.0).second();
        let [_, _, third, last] = self.0.0;
        GroupAddress::of_iana([second.get(), third, last])
    }
}

/// An IPv6 address.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct Ipv6Address([u8; Self::LEN]);

impl Ipv6Address {
    /// The octets of an address.
    pub const LEN: usize = 16;

    /// The address these octets hold, in transmission order.
    pub const fn new(octets: [u8; Self::LEN]) -> Self {
        Self(octets)
    }

    /// Its octets, in transmission order.
    pub const fn octets(self) -> [u8; Self::LEN] {
        self.0
    }

    /// Read the next address of `reader`.
    ///
    /// # Errors
    /// [`Error`]: fewer octets are left, and none is taken.
    pub fn read(reader: &mut Reader<'_>) -> Result<Self, Error> {
        reader.read().map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee802_wire::Eui48;

    #[test]
    fn an_address_is_its_octets_and_their_number() {
        let address = Ipv4Address::new([192, 0, 2, 1]);
        assert_eq!(address.octets(), [192, 0, 2, 1]);
        assert_eq!(address.as_octets(), &[192, 0, 2, 1]);
        assert_eq!(address.bits(), 0xc000_0201);
        assert_eq!(Ipv4Address::UNSPECIFIED.bits(), 0);
        assert_eq!(Ipv4Address::BROADCAST.bits(), u32::MAX);
        assert_eq!(Ipv4Address::from_bits(0xc000_0201), address);
    }

    #[test]
    fn an_address_is_read_whole_or_not_at_all() {
        let mut octets = [0; Ipv4Address::LEN + Ipv6Address::LEN];
        for (index, octet) in octets.iter_mut().enumerate() {
            *octet = u8::try_from(index).unwrap();
        }
        let mut reader = Reader::new(&octets);
        assert_eq!(
            Ipv4Address::read(&mut reader),
            Ok(Ipv4Address::new([0, 1, 2, 3]))
        );
        let mut expected = [0; Ipv6Address::LEN];
        expected.copy_from_slice(&octets[4..]);
        let address = Ipv6Address::read(&mut reader).unwrap();
        assert_eq!(address, Ipv6Address::new(expected));
        assert_eq!(address.octets(), expected);
        assert!(Ipv4Address::read(&mut Reader::new(&octets[..3])).is_err());
        assert!(Ipv6Address::read(&mut Reader::new(&octets[..15])).is_err());
    }

    /// RFC 1112, 4 and 6.4: the class has four bits, and nine bits of a group are not in its station address.
    #[test]
    fn a_group_has_its_station_address_and_shares_it_with_others() {
        let station = |address| Some(Ipv4Group::new(Ipv4Address::new(address))?.station().get());
        let of = |last: [u8; 3]| Some(Eui48::new([0x01, 0, 0x5E, last[0], last[1], last[2]]));
        assert_eq!(station([224, 0, 0, 0]), of([0, 0, 0]));
        assert_eq!(station([224, 0, 0, 251]), of([0, 0, 251]));
        assert_eq!(station([239, 128, 0, 251]), of([0, 0, 251]));
        assert_eq!(station([239, 255, 255, 255]), of([0x7F, 255, 255]));
        assert_eq!(station([223, 255, 255, 255]), None);
        assert_eq!(station([240, 0, 0, 0]), None);
        assert_eq!(station([255, 255, 255, 255]), None);
    }
}
