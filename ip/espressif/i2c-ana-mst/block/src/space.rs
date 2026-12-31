//! The addresses of the analog register space, the master's two hosts and the way to each block.
//!
//! These are values and perform no access. The fields of the space's byte registers are
//! `oer-portable-bus-byte-registers`'s. A chip's register access crate writes its dictionary of the analog blocks in
//! them, and its table of the routes: no code of this unit knows a block.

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
    pub const fn register(self, index: u8) -> Address {
        Address::new(self.0, index)
    }
}

/// One byte of the analog register space: its block's code and its index there.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Address {
    block: u8,
    index: u8,
}

impl Address {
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

/// A host of the master.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Host {
    Host0,
    Host1,
}

/// The way to an analog block: the host that serves it and how a command names it.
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
    pub const fn address(self, index: u8) -> Address {
        Address::new(self.command_code, index)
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
    pub address: Address,
    pub mask: u8,
    pub epoch: &'static str,
}

/// One byte that a route reaches: its original request code is kept apart from the byte, for an alias may lie on another
/// host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    route: Route,
    index: u8,
}

impl Request {
    /// The byte `index` of the block that `route` reaches.
    pub const fn new(route: Route, index: u8) -> Self {
        Self { route, index }
    }
    /// The request's route, with its original request code.
    pub const fn route(self) -> Route {
        self.route
    }
    /// The byte the request reaches.
    pub const fn address(self) -> Address {
        self.route.address(self.index)
    }
    /// The byte's index in its block.
    pub const fn index(self) -> u8 {
        self.index
    }
}

#[cfg(test)]
mod tests;
