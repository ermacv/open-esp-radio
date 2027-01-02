#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of names: a host asks for the addresses of a name, and the device looks it up over its own network, as an
//! application of its would; it has the device look for others in the local network, by multicast DNS; and it reads by which name
//! the device is found itself, and ends that.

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
    endpoint FindHost = "names/find-host" => FoundHost;
    topic FoundHost = "names/found-host";
    endpoint ListOthers = "names/list-others" => Others;
    topic Others = "names/others";
    endpoint FindOther = "names/find-other" => FoundOther;
    topic FoundOther = "names/found-other";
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

/// A name of the local network, without what stands behind it: octets, as they came.
pub type Label = heapless::Vec<u8, NAME>;
/// The names of a list that are told.
pub const LISTED: usize = 3;
/// The texts of a service that are told, and how much of each.
pub const TEXTS: usize = 2;
pub const TEXT: usize = 32;

/// Look for a host of the local network.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FindHost {
    pub host: Label,
}

/// The answer to [`FindHost`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FoundHost {
    pub end: Result<heapless::Vec<[u8; 4], ADDRESSES>, Why>,
    pub us: u32,
}

/// Look for the other echoes of the local network.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ListOthers;

/// The answer to [`ListOthers`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Others {
    /// The first of them.
    pub names: heapless::Vec<Label, LISTED>,
    /// How many were found.
    pub count: u8,
    /// Whether there were more than the device keeps.
    pub more: bool,
    pub us: u32,
}

/// Where is this echo?
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FindOther {
    pub name: Label,
}

/// The answer to [`FindOther`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FoundOther {
    pub end: Result<Other, Why>,
    pub us: u32,
}

/// Where an echo is.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Other {
    /// The host's name; `None` of the address: it is not of the local network.
    pub host: Label,
    pub address: Option<[u8; 4]>,
    pub port: u16,
    pub texts: heapless::Vec<heapless::Vec<u8, TEXT>, TEXTS>,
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
        FindHost(FindHost) => command find_host,
        ListOthers(ListOthers) => command list_others,
        FindOther(FindOther) => command find_other,
    }
}
