#![no_std]
#![forbid(unsafe_code)]
//! The HIL link service: what a host asks of a radio of the device whatever its role is. It moves datagrams and a stream
//! over the echo's ports as fast as they go, and reads what the radio refused of what it received, what its MAC counted
//! and how its chains ended.
//!
//! The messages are shared by the images, which serve them through [`Request`] beside their role's own service, and the
//! host scenarios.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint ReadRefused = "link/read-refused" => Refused;
    topic Refused = "link/refused";
    endpoint MoveDatagrams = "link/move-datagrams" => DatagramsMoved;
    topic DatagramsMoved = "link/datagrams-moved";
    endpoint MoveStream = "link/move-stream" => StreamMoved;
    topic StreamMoved = "link/stream-moved";
    endpoint ReadChains = "link/read-chains" => Chains;
    topic Chains = "link/chains";
    endpoint ReadMac = "link/read-mac" => Mac;
    topic Mac = "link/mac";
    endpoint ReadOwnStops = "link/read-own-stops" => OwnStopsTold;
    topic OwnStopsTold = "link/own-stops";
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
    /// To two hosts at once, to each as fast as it takes it: none waits for the other's.
    ToTwo {
        hosts: [Host; 2],
    },
    /// To so many `hosts` by turns, a datagram to each: the first is `first`, and the others are at the addresses behind it, by the
    /// same port.
    ToAll {
        first: Host,
        hosts: u8,
    },
    /// What two hosts send at once, of which `second` is one.
    FromTwo {
        second: [u8; 4],
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Host {
    pub address: [u8; 4],
    pub port: u16,
}

/// The datagrams beside those that were asked for first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Others {
    None,
    /// The host's that came while the device sent, as it was asked for both ways.
    Meanwhile(u32),
    /// Those of the second of two hosts, and the number behind the highest.
    Second {
        datagrams: u32,
        next: u32,
    },
}

impl Others {
    pub const fn datagrams(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Meanwhile(datagrams) | Self::Second { datagrams, .. } => datagrams,
        }
    }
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
    /// Of two hosts, those of the first.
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
    /// The other datagrams.
    pub others: Others,
    /// What the radio refused from the host's question to its answer; `None` where no data flowed.
    pub refused: Option<Counts>,
    /// What the one hart of the station did meanwhile; `None` in an image that keeps no account.
    pub spent: Option<Spent>,
    /// MEASURE (764/10): the same of hart 1.
    pub of_hart_1: Option<OfHart1>,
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

/// MEASURE (764/10): what hart 1 did in a window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct OfHart1 {
    pub cycles: u32,
    pub instructions: u32,
    pub code_lines: u32,
    pub code_waited: u32,
    pub data_lines: u32,
    pub data_waited: u32,
    pub overflowed: bool,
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
    /// MEASURE (764/10): the same of hart 1.
    pub of_hart_1: Option<OfHart1>,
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

/// Read the stops that the radio's port asked for itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadOwnStops;

/// The answer to [`ReadOwnStops`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum OwnStopsTold {
    Told(OwnStops),
    /// The radio's level is gone.
    Unserved,
}

/// How many since the radio's parts were made, and what each that watches the hardware saw at the last. Two at once are
/// both told. It outlives the runs of the radio, and is told while none goes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct OwnStops {
    pub stops: u32,
    pub handler: Option<HandlerSaw>,
    pub ring: Option<RingSaw>,
    pub transmit: Option<TransmitSaw>,
    pub session: Option<PassFailed>,
}

/// Who says what a chip's radio told of its own stops, as the host hears it: the chip's HIL agent, for an image does not
/// know its chip's words.
pub trait TellsOwnStops {
    /// The radio's own record.
    type Own;
    fn told(own: &Self::Own) -> OwnStops;
}

/// What the MAC's handler saw.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HandlerSaw {
    /// Each that there was, in the order of their names.
    pub causes: [Option<HandlerCause>; 3],
    /// The word of the MAC's causes at the fatal assertion, where it was kept.
    pub raw: Option<u32>,
}

/// Why the handler left its line closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HandlerCause {
    /// The MAC's fatal assertion.
    Fatal,
    /// A cause that rose again behind each clear.
    Stands,
    /// Two entries in a row without a cause.
    Nothing,
}

/// What the walk of the receive ring saw.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RingSaw {
    /// A unit of a length that there is not, as its descriptor has it beside the buffer's size.
    Length { octets: u16, of: u16 },
    /// The ring's doorbell still pending past its settle.
    Doorbell,
    /// The last descriptor that was written is none any more.
    NoLast,
    /// It lies outside the ring, by its address's low bits.
    LastOutside { low: u32 },
    /// The next that is to be written does.
    NextOutside { low: u32 },
}

/// What the transmit device saw, on a hardware queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TransmitSaw {
    pub queue: u8,
    pub end: ChainEnd,
}

/// The end of a chain that the MAC must not give.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ChainEnd {
    /// None came within the longest exchange that there is.
    None,
    /// By a status that has no name, with its detail.
    Status { status: u8, detail: u8 },
    /// Of a protection exchange that failed, or of the frame's own, by a detail that the vendor has no end for.
    Detail,
}

/// What failed in a tracking pass of the PHY.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PassFailed {
    /// The wait that ran out, by its site's place in the chip's list; `None`: none did, for RF was not open.
    pub site: Option<u8>,
}

oer_protocols_host_link_device::service! {
    /// The link service's requests.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        ReadRefused(ReadRefused) => command read_refused,
        MoveDatagrams(MoveDatagrams) => command move_datagrams,
        MoveStream(MoveStream) => command move_stream,
        ReadChains(ReadChains) => command read_chains,
        ReadMac(ReadMac) => command read_mac,
        ReadOwnStops(ReadOwnStops) => command read_own_stops,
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
