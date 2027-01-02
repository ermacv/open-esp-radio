#![no_std]
#![forbid(unsafe_code)]
//! The HIL station service: what a host asks of a Wi-Fi station of the device. It names the network with its
//! password, connects and disconnects it, ends the radio, and reads where the station stands and the address
//! behind it.
//!
//! The messages are shared by the image, which serves them through [`Request`], and the host scenario.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest name of a network, and the longest password.
pub const NAME: usize = 32;
pub const PASSWORD: usize = 63;
/// The most octets of an identifier of a password.
pub const IDENTIFIER: usize = 32;

oer_protocols_host_link_wire::messages! {
    endpoint NameNetwork = "station/name-network" => Named;
    topic Named = "station/named";
    endpoint Connect = "station/connect" => Connected;
    topic Connected = "station/connected";
    endpoint Disconnect = "station/disconnect" => Disconnected;
    topic Disconnected = "station/disconnected";
    endpoint EndRadio = "station/end-radio" => RadioEnded;
    topic RadioEnded = "station/radio-ended";
    endpoint Read = "station/read" => Stands;
    topic Stands = "station/stands";
}

/// The network of the next [`Connect`]. Its secret is made of the password before the answer. The password
/// goes over the console of the stand alone, and the device keeps none.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct NameNetwork {
    pub name: heapless::Vec<u8, NAME>,
    pub password: heapless::Vec<u8, PASSWORD>,
    pub security: Security,
}

/// By what the network is joined.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Security {
    /// By the pre-shared key alone.
    Wpa2,
    /// By SAE alone.
    Wpa3,
    /// The same, by the one of the network's passwords that has this identifier.
    Wpa3Named(heapless::Vec<u8, IDENTIFIER>),
    /// By SAE where the network has it, else by the pre-shared key.
    Wpa2AndWpa3,
}

/// The answer to [`NameNetwork`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Named {
    Taken {
        /// How long the secret took.
        secret_us: u32,
    },
    /// The name, the password or its identifier has a length that none has.
    Unfit,
    /// No secret came of the password.
    NoSecret,
}

/// Link the station to the network, and answer as a link stands or none comes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Connect;

/// The answer to [`Connect`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Connected {
    Linked(Linked),
    GivenUp(Why),
    /// The image knows no network: none was named.
    NoNetwork,
    /// It was not taken: a link stands, or the controller is gone.
    Refused,
    /// Another command took its place.
    Replaced,
}

/// A link that stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Linked {
    pub channel: u8,
    pub protection: Protection,
    pub demand: HeDemand,
}

/// Whether the station meets what its network's basic HE set asks (IEEE Std 802.11-2024, 26.17.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HeDemand {
    /// It does, or the link has no HE.
    Met,
    /// It does not, nor does the access point: joined with HE all the same.
    Disregarded,
}

/// How it is protected.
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

/// How the station reads the beacons of its link.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Beacons {
    /// As anybody's.
    Open,
    /// By the access point's key.
    Proven,
    /// Not at all: so many came in a silence of proven ones.
    Refused(Refusals),
}

/// The beacons that were refused since the last one that was proven, by their reasons.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Refusals {
    pub unprotected: u16,
    pub unknown_key: u16,
    pub replayed: u16,
    pub forged: u16,
}

/// Why there is no link.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Why {
    /// Nobody of that name answered.
    NotFound,
    /// The four-way handshake failed: so a wrong password of WPA2 ends.
    Handshake,
    /// The SAE exchange failed: so a wrong password of WPA3 ends.
    Sae,
    /// The access point refused it by this status: 123 where it has no password of the identifier.
    SaeRefused {
        status: u16,
    },
    /// The network has no hash to element, and the password has an identifier.
    NoHashToElement,
    Authentication,
    Association,
    /// The access point sent the station away.
    AccessPoint {
        reason: u16,
    },
    /// The access point was heard no more.
    Lost,
    /// The same, and since its last beacon that verified so many came in its name that did not.
    BeaconsRefused(Refusals),
    /// The first beacon that verified has another channel or another name than the open ones.
    BeaconContradicts,
    /// The radio did not start, or failed.
    Radio,
    /// The application asked for it.
    Requested,
    /// The machine did not take the attempt.
    NotTaken,
    /// The random source gave nothing for a nonce, a Commit of SAE or the number of an SA Query.
    NoRandom,
    /// The access point did not confirm the association in time.
    SaQueryTimeout,
    /// The network admits no format, no member, or no EDCA set of ours.
    NotAdmitted,
    /// The association came without the format that was asked for.
    FormatNotGranted,
    /// A frame that had to go was refused.
    TransmitRefused,
    /// The arbiter gave no channel, or sent the station away.
    Arbiter,
    /// The radio's run ended by itself under the link: its port asked for the stop, or the radio did not come to a
    /// channel.
    PortFailed,
}

/// End the link and the Connect.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Disconnect;

/// The answer to [`Disconnect`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Disconnected {
    Done,
    /// The controller is gone.
    Unserved,
}

/// End the installation, and take down all that is under it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct EndRadio;

/// The answer to [`EndRadio`], once all is down.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RadioEnded {
    Done,
    Unserved,
}

/// Read where the station and the network behind it stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Read;

/// The answer to [`Read`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stands {
    /// Whether the network said that each of its access points has WPA3, since the radio began.
    pub transition: Transition,
    /// The station's own address on the air.
    pub own: [u8; 6],
    pub link: LinkStands,
    /// How often a link that stood was over.
    pub interrupted: u32,
    /// The attempts that failed and the links that were over since the image's start, and why the last.
    pub failures: u32,
    pub last_failure: Option<Why>,
    /// How often the random source was refused by its own health tests.
    pub random_failures: u32,
    /// The IPv4 address in use.
    pub address: Option<[u8; 4]>,
    /// When the link and the address came last, on the device's clock.
    pub linked_us: u64,
    pub leased_us: u64,
    pub now_us: u64,
    pub beacons: Beacons,
    /// How often the beacons were read otherwise than before.
    pub beacon_news: u32,
}

/// The link.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LinkStands {
    None,
    Linked(Linked),
    /// It is over, and another is sought.
    Interrupted(Why),
    GivenUp(Why),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Transition {
    Unsaid,
    /// It did: the station comes by the pre-shared key no more.
    Over,
}

oer_protocols_host_link_device::service! {
    /// The station service's requests.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        NameNetwork(NameNetwork) => command name_network,
        Connect(Connect) => command connect,
        Disconnect(Disconnect) => command disconnect,
        EndRadio(EndRadio) => command end_radio,
        Read(Read) => observe read,
    }
}
