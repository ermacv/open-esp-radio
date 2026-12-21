//! The transport of the Espressif analog register space: the block codes,
//! the byte addresses, the two hosts of the analog I2C master and the routes
//! a chip's model gives each block. The fields of its byte registers are
//! the shape's vocabulary, `oer-chips-family-registers-byte-registers`.
//!
//! These are values about the hardware; they perform no access. A chip's
//! PAC writes its generated `analog_i2c` dictionary in them, and the chip's
//! analog bus IP block (`ip/i2c-ana-mst`) takes their hosts.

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
