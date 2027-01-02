#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of names: a host asks for the addresses of a name, and the device looks it up over its own network, as an
//! application of its would.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest name that a host asks for.
pub const NAME: usize = 64;
/// The addresses that are told.
pub const ADDRESSES: usize = 4;

oer_protocols_host_link_wire::messages! {
    endpoint LookUp = "names/look-up" => LookedUp;
    topic LookedUp = "names/looked-up";
}

/// Look `name` up, for a minute at the most.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LookUp {
    pub name: heapless::String<NAME>,
}

/// The answer to [`LookUp`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LookedUp {
    pub end: End,
    /// How long it took.
    pub us: u32,
}

/// How a look for a name ended.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum End {
    Found {
        addresses: heapless::Vec<[u8; 4], ADDRESSES>,
        holds_seconds: u32,
    },
    None(Why),
    /// It is no name of a host.
    Unfit,
    /// The minute is over.
    GivenUp,
}

/// Why a name has no address.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Why {
    NoSuchName,
    NoAddress,
    Failed,
    Silent,
    TooLong,
    NoServers,
    Local,
    Retired,
}

oer_protocols_host_link_device::service! {
    /// The service's request.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        LookUp(LookUp) => command look_up,
    }
}
