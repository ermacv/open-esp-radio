//! Places in the vendor's memory: an octet or a word of an object of his data, of a structure that a pair gives, of a
//! block that the run gave.
//!
//! His structures are no block of the chip, and no fact of ours names their fields: a place there is a number, cited
//! where it is written. A place in a block is an [`Offset`], made of the register's generated name. So the two are two
//! types, and a number does not pass for a register's place.

use oer_analysis_riscv_execute::Memory;
use oer_portable_values_address_space::{Address, Image as Space, Offset};

/// So many octets from the start of an object or a structure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Within(Offset);

impl Within {
    /// The first octet.
    pub const START: Self = Self::octets(0);

    /// The octet of the number `octets`.
    pub const fn octets(octets: u32) -> Self {
        Self(Offset::new(octets))
    }

    /// The place `self` of the element `index` of a table whose elements have `length` octets.
    pub const fn of_element(self, index: u32, length: u32) -> Self {
        Self::octets(index.wrapping_mul(length).wrapping_add(self.get()))
    }

    /// Where `address` lies behind `base`; none where it lies ahead of it or `length` octets behind it and more.
    pub fn of(address: Address<Space>, base: Address<Space>, length: u32) -> Option<Self> {
        address
            .checked_sub(base)
            .filter(|offset| offset.get() < length)
            .map(Self)
    }

    /// Its address in the object at `base`.
    pub fn at(self, base: Address<Space>) -> Option<Address<Space>> {
        base.checked_add(self.0)
    }

    /// The octets before it.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// The `length` octets of `memory` from `at` on; none where it does not hold each of them.
pub fn read(memory: &Memory, at: Address<Space>, length: u32) -> Option<Vec<u8>> {
    memory.read(at, Offset::new(length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_lies_inside_its_object_alone() {
        let base = Address::new(0x1000);
        let of = |address| Within::of(Address::new(address), base, 8);
        assert_eq!(of(0x1000), Some(Within::START));
        assert_eq!(of(0x1007), Some(Within::octets(7)));
        assert_eq!(of(0x1008), None);
        assert_eq!(of(0xfff), None);
        assert_eq!(Within::octets(7).at(base), Some(Address::new(0x1007)));
        assert_eq!(Within::octets(8).of_element(3, 56), Within::octets(176));
    }
}
