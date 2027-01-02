#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of names: a host asks for the addresses of a name, and the device looks it up over its own network, as an
//! application of its would; and it reads by which name the device is found itself, and ends that.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest name that a host asks for.
pub const NAME: usize = 64;
/// The addresses that are told.
pub const ADDRESSES: usize = 4;

oer_protocols_host_link_wire::messages! {
    endpoint LookUp = "names/look-up" => LookedUp;
    topic LookedUp = "names/looked-up";
    endpoint ReadOwnNames = "names/read-own" => OwnNames;
    topic OwnNames = "names/own";
    endpoint TakeLeave = "names/take-leave" => Left;
    topic Left = "names/left";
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

/// By which names is the device found?
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadOwnNames;

/// The answer to [`ReadOwnNames`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct OwnNames {
    /// Where it is, if it is anywhere.
    pub address: Option<[u8; 4]>,
    pub host: OwnName,
    pub service: OwnName,
}

/// A name of the device's, without what stands behind it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct OwnName {
    pub octets: heapless::Vec<u8, NAME>,
    pub stands: OwnStands,
}

/// How a name of the device's stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum OwnStands {
    /// It asks yet whether anybody has it.
    Asked,
    Ours,
}

/// The device takes back what it told of itself, and is found no more until its next start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TakeLeave;

/// The answer to [`TakeLeave`], as it has gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Left {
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
        ReadOwnNames(ReadOwnNames) => command read_own_names,
        TakeLeave(TakeLeave) => command take_leave,
    }
}
