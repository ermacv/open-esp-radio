#![no_std]
#![forbid(unsafe_code)]
//! The HIL access point service: what a host asks of an access point of the device. It names the network with its password,
//! has it served and ended, ends the radio, and reads where the network stands and who is on it.
//!
//! The messages are shared by the image, which serves them through [`Request`], and the host scenario.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest name of a network, and the longest password.
pub const NAME: usize = 32;
pub const PASSWORD: usize = 63;
/// The most clients that are told.
pub const CLIENTS: usize = 15;

oer_protocols_host_link_wire::messages! {
    endpoint NameNetwork = "access-point/name-network" => Named;
    topic Named = "access-point/named";
    endpoint Serve = "access-point/serve" => Served;
    topic Served = "access-point/served";
    endpoint Halt = "access-point/halt" => Halted;
    topic Halted = "access-point/halted";
    endpoint Remove = "access-point/remove" => Removed;
    topic Removed = "access-point/removed";
    endpoint EndRadio = "access-point/end-radio" => RadioEnded;
    topic RadioEnded = "access-point/radio-ended";
    endpoint Restart = "access-point/restart" => Restarts;
    topic Restarts = "access-point/restarts";
    endpoint Read = "access-point/read" => Stands;
    topic Stands = "access-point/stands";
    endpoint ReadClients = "access-point/read-clients" => Clients;
    topic Clients = "access-point/clients";
}

/// The network of the next [`Serve`]. Its secret is made of the password before the answer. The password goes over the console
/// of the stand alone, and the device keeps none.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct NameNetwork {
    pub name: heapless::Vec<u8, NAME>,
    pub password: heapless::Vec<u8, PASSWORD>,
    pub security: Security,
}

/// By what the network is joined.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Security {
    /// By the pre-shared key alone.
    Wpa2,
    /// By SAE alone.
    Wpa3,
    /// By either, both in one RSN element.
    Wpa2AndWpa3,
    /// By either: the pre-shared key alone in the RSN element, and SAE in the elements that override it.
    Wpa3Overriding,
}

/// The answer to [`NameNetwork`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Named {
    Taken {
        /// How long the secret took.
        secret_us: u32,
    },
    /// The name or the password has a length that none has.
    Unfit,
    /// No secret came of the password.
    NoSecret,
}

/// Have the network run, and answer as it does or as none comes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Serve;

/// The answer to [`Serve`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Served {
    /// It runs on this channel.
    Serves {
        channel: u8,
    },
    GivenUp(Why),
    /// The image knows no network: none was named.
    NoNetwork,
    /// It was not taken: a network runs, or the controller is gone.
    Refused,
    /// Another command took its place.
    Replaced,
}

/// Why no network runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Why {
    /// The radio did not start, or failed.
    Radio,
    /// The radio's run ended by itself: its port asked for the stop, or the radio did not come to a channel.
    PortFailed,
    /// It was not started above the radio.
    NotStarted,
}

/// End the network, every client told.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Halt;

/// The answer to [`Halt`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Halted {
    Done,
    /// The controller is gone.
    Unserved,
}

/// Send the client of this address away.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Remove {
    pub client: [u8; 6],
}

/// The answer to [`Remove`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Removed {
    /// It leaves, and is told so first.
    Leaves,
    /// No client has the address, or it leaves already.
    NotThere,
    /// The controller is gone.
    Unserved,
}

/// Start the chip anew, as behind a loss of its power: no client is told, and the network's name is forgotten.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Restart;

/// The answer to [`Restart`]: the chip's reset follows it at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Restarts;

/// End the installation, and take down all that is under it. The network's name is forgotten with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct EndRadio;

/// The answer to [`EndRadio`], once all is down.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RadioEnded {
    Done,
    Unserved,
}

/// Read where the network stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Read;

/// The answer to [`Read`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stands {
    /// The access point's own address on the air.
    pub own: [u8; 6],
    pub network: NetworkStands,
    /// How often a network that ran was over by itself.
    pub interrupted: u32,
    pub now_us: u64,
}

/// The network.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum NetworkStands {
    None,
    Serves {
        channel: u8,
    },
    /// It rests for the station beside it, and serves again by itself.
    GivesWay,
    /// It is over, and another is made.
    Interrupted(Why),
    GivenUp(Why),
}

/// Read who is on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadClients;

/// The answer to [`ReadClients`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Clients {
    /// How many came and how many went since the radio began: who passed between two readings is seen by these.
    pub joined: u32,
    pub left: u32,
    pub places: [Place; CLIENTS],
}

impl Clients {
    /// Nobody.
    pub const NOBODY: Self = Self {
        joined: 0,
        left: 0,
        places: [Place::Free; CLIENTS],
    };

    /// Those that are there.
    pub fn iter(&self) -> impl Iterator<Item = &Client> {
        self.places.iter().filter_map(|place| match place {
            Place::Free => None,
            Place::Of(client) => Some(client),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Place {
    Free,
    Of(Client),
}

/// A client that joined.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Client {
    pub address: [u8; 6],
    pub protection: Protection,
    /// Since when, on the device's clock.
    pub since_ms: u32,
}

/// How its link is protected.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Protection {
    Open,
    Rsn { akm: Akm, management: Management },
}

/// By which its keys were made (IEEE Std 802.11-2024, Table 9-190).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Akm {
    Psk,
    PskSha256,
    Sae,
}

/// Whether its robust management frames are protected.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Management {
    Protected,
    Unprotected,
}

oer_protocols_host_link_device::service! {
    /// The access point service's requests.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        NameNetwork(NameNetwork) => command name_network,
        Serve(Serve) => command serve,
        Halt(Halt) => command halt,
        Remove(Remove) => command remove,
        EndRadio(EndRadio) => command end_radio,
        Restart(Restart) => command restart,
        Read(Read) => observe read,
        ReadClients(ReadClients) => observe read_clients,
    }
}
