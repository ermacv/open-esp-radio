#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
//! The vocabulary of the Espressif analog register space: a field of one
//! byte register, the block codes, the byte addresses, the two hosts of the
//! analog I2C master and the routes a chip's model gives each block.
//!
//! These are values about the hardware; they perform no access. A chip's
//! PAC writes its generated `analog_i2c` dictionary in them, and the chip's
//! HAL bus (`peripherals::analog_bus`) takes their hosts.

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use core::marker::PhantomData;

/// The named values of one analog field, as the chip's register model
/// declares them: a type the PAC renders beside its field, whose every
/// value's code fits the field's width ([`Code::new`], in the type's own
/// const items).
pub trait Dictionary: Copy {
    /// The width in bits of the field the values are codes of.
    const WIDTH: u8;
}

/// A code of the dictionary `D`: below `1 << D::WIDTH` by construction, so
/// it fits every field of `D` ([`AnalogField::typed`]).
#[derive(Debug, Eq, PartialEq)]
pub struct Code<D> {
    code: u8,
    dictionary: PhantomData<D>,
}

impl<D> Clone for Code<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for Code<D> {}

impl<D: Dictionary> Code<D> {
    /// `code`, when it fits `D`'s width: a dictionary builds its values'
    /// codes in const items, which then refuse to build a code that does not
    /// fit.
    pub const fn new(code: u8) -> Option<Self> {
        if D::WIDTH < 8 && code >> D::WIDTH != 0 {
            return None;
        }
        Some(Self {
            code,
            dictionary: PhantomData,
        })
    }

    /// The code, unshifted.
    pub const fn get(self) -> u8 {
        self.code
    }
}

/// Bits `msb..=lsb` of one analog byte register, whose values are `V`: a
/// code (`u8`) the field checks, or a [`Dictionary`] whose every value fits.
#[derive(Debug, Eq, PartialEq)]
pub struct AnalogField<Address, V = u8> {
    address: Address,
    msb: u8,
    lsb: u8,
    mask: u8,
    values: PhantomData<V>,
}

impl<Address: Clone, V> Clone for AnalogField<Address, V> {
    fn clone(&self) -> Self {
        Self {
            address: self.address.clone(),
            msb: self.msb,
            lsb: self.lsb,
            mask: self.mask,
            values: PhantomData,
        }
    }
}

impl<Address: Copy, V> Copy for AnalogField<Address, V> {}

impl<Address: Copy> AnalogField<Address> {
    /// The field, when `lsb <= msb <= 7`.
    pub const fn new(address: Address, msb: u8, lsb: u8) -> Option<Self> {
        if lsb <= msb && msb < 8 {
            let Some(upper_shift) = 7_u8.checked_sub(msb) else {
                return None;
            };
            let mask = (u8::MAX << lsb) & (u8::MAX >> upper_shift);
            Some(Self {
                address,
                msb,
                lsb,
                mask,
                values: PhantomData,
            })
        } else {
            None
        }
    }

    /// `value` in the field's place, when it fits the field; `None`
    /// otherwise. A constant is built in a const item, which then refuses
    /// to build when the value does not fit.
    ///
    /// The vendor leaf (`phy_i2c_writeReg_Mask`) ORs `value << lsb` in
    /// unmasked, so a wider value would also set bits above the field; such
    /// values are refused here.
    pub const fn place(self, value: u8) -> Option<FieldValue<Address>> {
        if value & !(self.mask >> self.lsb) != 0 {
            return None;
        }
        Some(FieldValue {
            field: self.untyped(),
            bits: value << self.lsb,
        })
    }

    /// The field whose values are `D`'s, when `D` is the field's width:
    /// the chip's PAC builds it in a const item, which then refuses a
    /// dictionary of another width.
    pub const fn typed<D: Dictionary>(self) -> Option<AnalogField<Address, D>> {
        let width = match self.msb.checked_sub(self.lsb) {
            Some(span) => span.checked_add(1),
            None => None,
        };
        if matches!(width, Some(width) if width == D::WIDTH) {
            Some(AnalogField {
                address: self.address,
                msb: self.msb,
                lsb: self.lsb,
                mask: self.mask,
                values: PhantomData,
            })
        } else {
            None
        }
    }
}

impl<Address: Copy, D: Dictionary> AnalogField<Address, D> {
    /// `value` in the field's place: its code fits the field, as the field
    /// is `D`'s width, so nothing is refused.
    pub const fn place(self, value: Code<D>) -> FieldValue<Address> {
        FieldValue {
            field: self.untyped(),
            bits: value.get() << self.lsb,
        }
    }
}

impl<Address: Copy, V> AnalogField<Address, V> {
    pub const fn bit_range(self) -> (u8, u8) {
        (self.msb, self.lsb)
    }

    pub const fn address(self) -> Address {
        self.address
    }

    /// The same field at `address`, its values kept: the field on the byte
    /// a route reaches.
    pub const fn with_address<Other: Copy>(self, address: Other) -> AnalogField<Other, V> {
        AnalogField {
            address,
            msb: self.msb,
            lsb: self.lsb,
            mask: self.mask,
            values: PhantomData,
        }
    }

    /// Whether `other` lies in the same bits of its byte: a value of one
    /// applies to the other.
    pub const fn same_lanes<Other: Copy, W>(self, other: AnalogField<Other, W>) -> bool {
        self.msb == other.msb && self.lsb == other.lsb
    }

    /// The field's code in `byte`, as `phy_i2c_readReg_Mask` extracts it.
    pub const fn extract(self, byte: u8) -> u8 {
        (byte & self.mask) >> self.lsb
    }

    /// The field's value as `byte` holds it: it fits by construction.
    pub const fn value_in(self, byte: u8) -> FieldValue<Address> {
        FieldValue {
            field: self.untyped(),
            bits: byte & self.mask,
        }
    }

    /// Replace the field with the low bits of `value`, preserving every
    /// other lane. Callers that explicitly truncate a byte input use this;
    /// checked transactions use [`AnalogField::place`].
    pub const fn insert_truncated(self, byte: u8, value: u8) -> u8 {
        (byte & !self.mask) | ((value << self.lsb) & self.mask)
    }

    /// The field's lanes, its values' type left: what a placed value names.
    const fn untyped(self) -> AnalogField<Address> {
        AnalogField {
            address: self.address,
            msb: self.msb,
            lsb: self.lsb,
            mask: self.mask,
            values: PhantomData,
        }
    }
}

/// A field's value in its place: the field it was placed for (its byte
/// register's address and its lanes) and the bits it holds there. Only a
/// field makes one ([`AnalogField::place`], [`AnalogField::value_in`]), so
/// it always fits its lanes and names the register it is written to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FieldValue<Address> {
    field: AnalogField<Address>,
    bits: u8,
}

impl<Address: Copy> FieldValue<Address> {
    /// The field the value was placed for.
    pub const fn field(self) -> AnalogField<Address> {
        self.field
    }

    /// The byte register the value is written to: its field's.
    pub const fn address(self) -> Address {
        self.field.address
    }

    /// `byte` with the field's lanes replaced by this value and every other
    /// lane kept, as `phy_i2c_writeReg_Mask` composes it.
    pub const fn apply(self, byte: u8) -> u8 {
        (byte & !self.field.mask) | self.bits
    }

    /// The value, unshifted.
    pub const fn value(self) -> u8 {
        self.bits >> self.field.lsb
    }
}

/// One analog block's code.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BlockCode(u8);

impl BlockCode {
    pub const fn new(code: u8) -> Self {
        Self(code)
    }
    pub const fn code(self) -> u8 {
        self.0
    }
    pub const fn register(self, index: u8) -> ByteAddress {
        ByteAddress::new(self.0, index)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ByteAddress {
    block: u8,
    index: u8,
}

impl ByteAddress {
    pub const fn new(block: u8, index: u8) -> Self {
        Self { block, index }
    }
    pub const fn block(self) -> u8 {
        self.block
    }
    pub const fn index(self) -> u8 {
        self.index
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Host {
    Host0,
    Host1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Route {
    pub request_code: u8,
    pub command_code: u8,
    pub host: Host,
    /// Slave selection, not a mask of readable data bits.
    pub read_select: u16,
    pub read_mask_bits: u8,
}

impl Route {
    pub const fn address(self, index: u8) -> ByteAddress {
        ByteAddress::new(self.command_code, index)
    }
    /// The read mask field's three octets, least significant first: the
    /// complement of the sixteen-bit selection with `0xff` above it. The
    /// route's width decides the published word's top octet, which is not
    /// this field.
    pub const fn read_mask_octets(self) -> [u8; 3] {
        let [low, high] = (!self.read_select).to_le_bytes();
        [low, high, 0xff]
    }
}

/// One byte admitted by a finite diagnostic epoch, with independently
/// reviewed comparison lanes. The mask supplies no reset or bit semantics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureRegister {
    pub address: ByteAddress,
    pub mask: u8,
    pub epoch: &'static str,
}

#[cfg(test)]
mod tests;
