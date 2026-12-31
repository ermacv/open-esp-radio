#![no_std]
#![forbid(unsafe_code)]
//! The HIL station service: what a host asks of a Wi-Fi station of the device. It names the network with its
//! password, connects and disconnects it, ends the radio, and reads where the station stands, the address
//! behind it and what the radio refused of what it received.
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
    endpoint ReadRefused = "station/read-refused" => Refused;
    topic Refused = "station/refused";
    endpoint MoveDatagrams = "station/move-datagrams" => DatagramsMoved;
    topic DatagramsMoved = "station/datagrams-moved";
    endpoint MoveStream = "station/move-stream" => StreamMoved;
    topic StreamMoved = "station/stream-moved";
    endpoint ReadChains = "station/read-chains" => Chains;
    topic Chains = "station/chains";
    endpoint ReadMac = "station/read-mac" => Mac;
    topic Mac = "station/mac";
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
    /// The station takes no network now.
    Refused,
}

/// Link the station to the network, and answer as a link stands or none comes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Connect;

/// The answer to [`Connect`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Connected {
    Linked(Linked),
    GivenUp(Why),
    /// It knows no network: none was named since the radio began.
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
    Other,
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

/// Ask the radio what it refused of what it received, since the installation began.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadRefused;

/// The answer to [`ReadRefused`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Refused {
    Counted(Counts),
    /// No data flows now.
    NoData,
    Unserved,
}

/// The units refused, by reason, those for want of the network by their MSDUs; each count saturates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Counts {
    /// The unit waited for the network in the one place of its kind, and the ring stood for that.
    pub no_place_to_wait: u16,
    /// It waited for the network too long.
    pub late: u16,
    /// A fragment, or an MSDU of fragments, that came to nothing.
    pub fragment: u16,
    pub link_held: u16,
    pub no_link: u16,
    pub foreign: u16,
    pub unverified: u16,
    pub no_key: u16,
    pub earlier_key: u16,
    pub replayed: u16,
    pub duplicate: u16,
    pub own: u16,
    pub aggregated_eapol: u16,
    pub undecapsulable: u16,
    pub amsdu_addresses: u16,
    pub no_agreement: u16,
    pub reorder: u16,
    /// Not refused, but counted beside them: the units that the port joined of two buffers and of three, and
    /// those of either that were lent.
    pub joined_two: u16,
    pub joined_three: u16,
    pub joined_lent: u16,
    /// The units of which the network got a part before the rest, and their MSDUs that it did not get.
    pub in_parts: u16,
    pub in_parts_lost: u16,
    /// The MSDUs that were refused since the ring stood for the long place of their unit: among
    /// `no_place_to_wait` too.
    pub gave_way: u16,
}

impl Counts {
    /// Those that came behind `before`, an earlier reading of the same installation.
    #[must_use]
    pub const fn since(&self, before: &Self) -> Self {
        Self {
            no_place_to_wait: self
                .no_place_to_wait
                .saturating_sub(before.no_place_to_wait),
            late: self.late.saturating_sub(before.late),
            fragment: self.fragment.saturating_sub(before.fragment),
            link_held: self.link_held.saturating_sub(before.link_held),
            no_link: self.no_link.saturating_sub(before.no_link),
            foreign: self.foreign.saturating_sub(before.foreign),
            unverified: self.unverified.saturating_sub(before.unverified),
            no_key: self.no_key.saturating_sub(before.no_key),
            earlier_key: self.earlier_key.saturating_sub(before.earlier_key),
            replayed: self.replayed.saturating_sub(before.replayed),
            duplicate: self.duplicate.saturating_sub(before.duplicate),
            own: self.own.saturating_sub(before.own),
            aggregated_eapol: self
                .aggregated_eapol
                .saturating_sub(before.aggregated_eapol),
            undecapsulable: self.undecapsulable.saturating_sub(before.undecapsulable),
            amsdu_addresses: self.amsdu_addresses.saturating_sub(before.amsdu_addresses),
            no_agreement: self.no_agreement.saturating_sub(before.no_agreement),
            reorder: self.reorder.saturating_sub(before.reorder),
            joined_two: self.joined_two.saturating_sub(before.joined_two),
            joined_three: self.joined_three.saturating_sub(before.joined_three),
            joined_lent: self.joined_lent.saturating_sub(before.joined_lent),
            in_parts: self.in_parts.saturating_sub(before.in_parts),
            in_parts_lost: self.in_parts_lost.saturating_sub(before.in_parts_lost),
            gave_way: self.gave_way.saturating_sub(before.gave_way),
        }
    }

    /// Those lost for want of room at the network: the MAC had acknowledged each.
    #[must_use]
    pub fn for_want_of_room(&self) -> u32 {
        [self.no_place_to_wait, self.late]
            .into_iter()
            .fold(0, |all, lost| u32::from(lost).saturating_add(all))
    }
}

/// Ask where the MAC's own counters of what it received and did not give stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadMac;

/// The answer to [`ReadMac`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Mac {
    Counted(MacLosses),
    /// No radio runs, whose MAC would count.
    NoRadio,
    Unserved,
}

/// The MAC's counters of what it received and did not give. Each goes on from its last value to zero: of two readings of
/// one run of the radio the difference says something ([`Self::since`]), one alone nothing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct MacLosses {
    /// The frames whose FCS was wrong, and those that found no buffer.
    pub spoiled: u16,
    pub without_a_buffer: u16,
    /// How often the store within the MAC was full.
    pub overflows: u16,
}

impl MacLosses {
    /// What was counted behind `before`, an earlier reading of the same run.
    #[must_use]
    pub const fn since(&self, before: &Self) -> Self {
        Self {
            spoiled: self.spoiled.wrapping_sub(before.spoiled),
            without_a_buffer: self.without_a_buffer.wrapping_sub(before.without_a_buffer),
            overflows: self.overflows.wrapping_sub(before.overflows),
        }
    }
}

/// Move numbered datagrams one way over the UDP port of the echo, as fast as they go, which echoes nothing
/// meanwhile. The first four octets of each are its number, the most significant first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct MoveDatagrams {
    pub way: Way,
    /// The octets of each that the device sends.
    pub octets: u16,
    /// How long: from the command, or from the first of the host's.
    pub ms: u32,
    /// The thousands of bits a second that the device sends of texts; `None`, as fast as it goes.
    pub kbit_per_s: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    ToTheHost {
        address: [u8; 4],
        port: u16,
    },
    FromTheHost,
    /// The device sends as fast as it can, and counts what the host sends it meanwhile.
    Both {
        address: [u8; 4],
        port: u16,
    },
    /// None goes. So many times the program computes for the time asked and leaves its hart to nobody of its level,
    /// so its network takes nothing of what comes, and behind each it takes for as long what the host sends.
    Computes {
        times: u8,
    },
}

/// The answer to [`MoveDatagrams`], behind its time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum DatagramsMoved {
    Moved(Moved),
    /// None came of the host's.
    NoneCame,
    /// A datagram has a number and lies in one packet.
    Unfit,
    /// The network is gone.
    Unserved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Moved {
    pub datagrams: u32,
    /// The octets of all their texts.
    pub octets: u32,
    /// The number behind the highest.
    pub next: u32,
    pub us: u32,
    /// How long of it the network's hart waited for an interrupt; `None` in an image that keeps no account.
    pub idle_us: Option<u32>,
    /// The same of the console's hart, where the network has one of its own.
    pub beside: Option<Beside>,
    /// The host's datagrams that came while the device sent, where it was asked for both ways.
    pub meanwhile: Option<u32>,
    /// What the radio refused from the host's question to its answer; `None` where no data flowed.
    pub refused: Option<Counts>,
    /// What the one hart of the station did meanwhile; `None` in an image that keeps no account.
    pub spent: Option<Spent>,
}

/// What a hart did from the host's question to its answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Spent {
    pub us: u32,
    /// How long of it the hart waited for an interrupt.
    pub idle_us: u32,
    /// All that its counters counted.
    pub all: Work,
    /// Of it the data's level, without the handlers that came over it, and those handlers.
    pub level: Work,
    pub handlers: Work,
    /// The hart's fetches and its loads and stores behind the cache.
    pub code: Bus,
    pub data: Bus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Work {
    pub cycles: u64,
    pub instructions: u64,
    /// How often its contexts were entered; none is counted of a whole hart.
    pub entries: u32,
}

/// What the cache counted of a bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Bus {
    pub lines_filled: u32,
    pub cycles_waited: u32,
    /// A count overflowed: they are not exact.
    pub overflowed: bool,
}

/// The console's hart, from the host's question to its answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Beside {
    pub us: u32,
    pub idle_us: u32,
}

/// The next connection to the TCP port of the echo goes one way, as fast as it goes, and echoes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct MoveStream {
    pub way: StreamWay,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StreamWay {
    /// The device gives whole segments for so many milliseconds, and ends its stream.
    ToTheHost { ms: u32 },
    /// It takes what comes until the host ends its stream.
    FromTheHost,
}

/// The answer to [`MoveStream`], behind the connection's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StreamMoved {
    Moved(Streamed),
    /// Nobody connected.
    NoneCame,
    /// The connection ended before its time, behind so many octets.
    Cut {
        octets: u32,
    },
    /// The network is gone.
    Unserved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Streamed {
    /// Those that the peer has, or that the device took.
    pub octets: u32,
    /// From the connection's beginning to the last of them.
    pub us: u32,
    /// As [`Moved::idle_us`] and [`Moved::beside`], and what the radio refused from the question to the answer.
    pub idle_us: Option<u32>,
    pub beside: Option<Beside>,
    pub refused: Option<Counts>,
    pub spent: Option<Spent>,
}

/// Ask how the chains ended that the station sent, since the installation began.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadChains;

/// The answer to [`ReadChains`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Chains {
    Counted(ChainCounts),
    /// The image counts none.
    NotCounted,
    Unserved,
}

/// The chains and their frames; each count saturates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ChainCounts {
    /// Those that a BlockAck answered, and those that nothing did.
    pub answered: u32,
    pub unanswered: u32,
    /// What became of their frames.
    pub acknowledged: u32,
    pub retried: u32,
    pub dropped: u32,
    /// The chains by their length: 1 to 4 frames, 5 to 8, and so on to 32.
    pub lengths: [u32; 8],
    /// The frames that went alone, however that ended.
    pub alone: u32,
    /// The frames of the network's that the radio gave up, each once, and those that it did not take.
    pub lost: LostFrames,
    pub not_taken: u32,
}

/// The frames that the radio gave up, by why. Each that a chain dropped is among them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LostFrames {
    /// Whether it went is not known.
    pub indeterminate: u32,
    /// Its time was over, as its chain settled or as it waited.
    pub expired: u32,
    pub retry_limit: u32,
    /// Its link ended, or its key.
    pub left_behind: u32,
    /// Its buffer was needed.
    pub held_too_long: u32,
}

oer_protocols_host_link_device::service! {
    /// The station service's requests.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        NameNetwork(NameNetwork) => command name_network,
        Connect(Connect) => command connect,
        Disconnect(Disconnect) => command disconnect,
        EndRadio(EndRadio) => command end_radio,
        Read(Read) => observe read,
        ReadRefused(ReadRefused) => command read_refused,
        MoveDatagrams(MoveDatagrams) => command move_datagrams,
        MoveStream(MoveStream) => command move_stream,
        ReadChains(ReadChains) => command read_chains,
        ReadMac(ReadMac) => command read_mac,
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, MacLosses};

    #[test]
    fn what_was_refused_before_the_datagrams_is_not_told_with_them() {
        let before = Counts {
            no_place_to_wait: 5,
            replayed: 2,
            ..Counts::default()
        };
        let now = Counts {
            no_place_to_wait: 12,
            late: 1,
            ..before
        };
        let meanwhile = now.since(&before);
        assert_eq!((meanwhile.no_place_to_wait, meanwhile.replayed), (7, 0));
        assert_eq!(meanwhile.for_want_of_room(), 8);
    }

    #[test]
    fn the_mac_s_counters_go_round_between_two_readings() {
        let of = |spoiled, without_a_buffer| MacLosses {
            spoiled,
            without_a_buffer,
            overflows: 4,
        };
        let meanwhile = of(2, 9).since(&of(u16::MAX, 7));
        assert_eq!(
            (
                meanwhile.spoiled,
                meanwhile.without_a_buffer,
                meanwhile.overflows
            ),
            (3, 2, 0)
        );
    }

    #[test]
    fn what_was_lost_for_want_of_room_is_told_from_what_was_refused_otherwise() {
        let counts = Counts {
            no_place_to_wait: 1,
            late: 300,
            foreign: 4_000,
            fragment: 5,
            ..Counts::default()
        };
        assert_eq!(counts.for_want_of_room(), 301);
    }
}
