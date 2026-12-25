#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of the Wi-Fi port under the data engine: a board that runs both sends frames to
//! others that do, and says what became of each.
//!
//! The boards run one image (`esp32s31-port`), one built as an access point and the others as its
//! stations. The host names the peers to each other and decides.
//!
//! A chain is counted by how its end was found. The MAC's handler counts the ends that it saw; a
//! chain settled after its own end was counted is [`Settled::by_interrupt`], one settled by another
//! look at the port is [`Settled::otherwise`].

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The octets of a frame's payload, behind its Ethernet header: its number and a pattern of it.
pub const PAYLOAD: usize = 200;
/// The EtherType of the frames: the local experimental one.
pub const ETHERTYPE: [u8; 2] = [0x88, 0xb5];
/// The Key ID of every group key: one on both sides of a radio that is both.
pub const GROUP_KEY_ID: u8 = 1;
/// The name of an access point's network.
pub const SSID: &[u8] = b"oer-wifi-port";
/// The most frames one [`Send`] goes with, so that its answer comes within the console's patience.
pub const MOST_FRAMES: u16 = 200;
/// The clients that an access point has places for.
pub const CLIENTS: usize = 4;
/// The most peers a board has: a radio that is both has its own access point besides, which is its
/// peer zero.
pub const PEERS: usize = CLIENTS + 1;

/// The payload of frame `number`.
#[must_use]
pub fn payload(number: u16) -> [u8; PAYLOAD] {
    let [low, high] = number.to_le_bytes();
    let mut at = 0_u8;
    [(); PAYLOAD].map(|()| {
        let here = at;
        at = at.wrapping_add(1);
        match here {
            0 => low,
            1 => high,
            _ => here.wrapping_add(low),
        }
    })
}

oer_protocols_hil_protocol::messages! {
    endpoint BringUp = "port/bring-up" => BroughtUp;
    topic BroughtUp = "port/brought-up";
    endpoint Join = "port/join" => Joined;
    topic Joined = "port/joined";
    endpoint StartBss = "port/start-bss" => BssStarted;
    topic BssStarted = "port/bss-started";
    endpoint HearGroup = "port/hear-group" => GroupHeard;
    topic GroupHeard = "port/group-heard";
    endpoint SendGroup = "port/send-group" => GroupSent;
    topic GroupSent = "port/group-sent";
    endpoint Probe = "port/probe" => Probed;
    topic Probed = "port/probed";
    endpoint Renew = "port/renew" => Renewed;
    topic Renewed = "port/renewed";
    endpoint Agree = "port/agree" => Agreement;
    topic Agreement = "port/agreement";
    endpoint Leave = "port/leave" => Left;
    topic Left = "port/left";
    endpoint Send = "port/send" => Sent;
    topic Sent = "port/sent";
    endpoint SetRate = "port/set-rate" => RateSet;
    topic RateSet = "port/rate-set";
    endpoint Relay = "port/relay" => Relays;
    topic Relays = "port/relays";
    endpoint EndRelay = "port/end-relay" => Relayed;
    topic Relayed = "port/relayed";
    endpoint Take = "port/take" => Taken;
    topic Taken = "port/taken";
    endpoint Stop = "port/stop" => Stopped;
    topic Stopped = "port/stopped";
    endpoint AskStart = "port/start" => Started;
    topic Started = "port/started";
    endpoint End = "port/end" => Ending;
    topic Ending = "port/ending";
}

/// Start the radio: the port and the engine's data over it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BringUp {}

/// What a start came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BroughtUp {
    /// The radio runs.
    Up {
        /// The address of its station, which is up where the build has one.
        station: [u8; 6],
        /// The address of its access point, likewise.
        access_point: [u8; 6],
        /// The octets of the port, in the place where it stays.
        port_octets: u32,
        /// The octets of the engine's room.
        engine_octets: u32,
        /// From the question for the MAC to the MAC, in microseconds.
        lent_micros: u32,
        /// From the question for the channel to its answer, in microseconds.
        channel_micros: u32,
    },
    /// It failed at this step of the pair's start: the next boot tries again.
    Failed {
        /// The step.
        phase: u32,
        /// Where in it.
        index: u32,
    },
    /// It was not tried.
    Refused(Refusal),
}

/// Link `peer`: a station's access point, or an access point's client `at`. A radio that is both
/// has its access point as peer zero, and its client `n` as peer `n + 1`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Join {
    /// The peer's number.
    pub at: u8,
    /// The other board.
    pub peer: [u8; 6],
    /// How frames go between the two.
    pub protection: Protection,
    /// Whether they are QoS Data, which alone goes under an agreement.
    pub qos: Qos,
}

/// Whether the frames of a link are QoS Data.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Qos {
    /// They are not.
    Without,
    /// They are, of TID 0, and the peer is an HT station.
    With,
}

/// What became of a [`Join`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Joined {
    /// The peer is linked, its key written.
    Joined,
    /// It was not.
    Refused(Refusal),
}

/// Start the access point's BSS: its interface receives, and its group is linked, under this key of
/// Key ID [`GROUP_KEY_ID`] when it is sealed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct StartBss {
    /// How the group's frames go.
    pub group: Protection,
}

/// What became of a [`StartBss`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BssStarted {
    /// The group is linked.
    Started,
    /// It was not.
    Refused(Refusal),
}

/// Install the group key of the station's network, of Key ID [`GROUP_KEY_ID`]. As a controller's,
/// it goes before a frame of the station's: a Probe Request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HearGroup {
    /// The key.
    pub key: Key,
}

/// What became of a [`HearGroup`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum GroupHeard {
    /// The key is installed.
    Installed,
    /// The frame behind it did not end within the bound.
    Hung,
    /// It was not.
    Refused(Refusal),
}

/// Send `frames` frames to the access point's group, numbered from `first`. No client sleeps, so
/// they wait for no beacon.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SendGroup {
    /// The number of the first.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
}

/// What became of a [`SendGroup`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum GroupSent {
    /// None waits any more; the handler counted so many ends of chains.
    Sent {
        /// The ends.
        ends: u16,
    },
    /// Some waited still at the bound.
    Hung,
    /// Nothing was sent.
    Refused(Refusal),
}

/// Send `frames` Probe Requests of the station's to everybody, for the network [`SSID`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Probe {
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
}

/// What became of a [`Probe`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Probed {
    /// So many went.
    Sent(u16),
    /// Nothing was sent.
    Refused(Refusal),
}

/// Put another key in the place of peer `at`'s.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Renew {
    /// The peer's number.
    pub at: u8,
    /// The key.
    pub key: Key,
}

/// What became of a [`Renew`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Renewed {
    /// The key was written.
    Renewed,
    /// It was not.
    Refused(Refusal),
}

/// Ask the station's access point for a Block Ack agreement of TID 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Agree {
    /// The window asked for.
    pub window: u16,
}

/// What became of an [`Agree`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Agreement {
    /// What goes at [`Rate::HtMcs7`] goes in aggregates from now on, within this window.
    Granted {
        /// The window.
        window: u16,
    },
    /// The access point refused, with this status code.
    Declined {
        /// The code.
        status: u16,
    },
    /// The request was not acknowledged.
    NotDelivered,
    /// No answer that the originator takes came in its time.
    Unanswered,
    /// It was not asked.
    Refused(Refusal),
}

/// Send `frames` frames to peer `at`, numbered from `first`, and end its link while a chain of them
/// is on the air. The interface's reception ends with the last link.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Leave {
    /// The peer's number.
    pub at: u8,
    /// The number of the first frame.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most: half of them, rounded down, settle before
    /// the link ends.
    pub frames: u16,
}

/// What became of a [`Leave`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Left {
    /// The link ended.
    Left {
        /// The chains that had settled.
        settled: Settled,
        /// The frames of the chain that was on the air.
        on_the_air: u32,
    },
    /// Half of the frames did not settle within the bound: what did. The link stands.
    Hung(Settled),
    /// The port asked for its stop. The link stands.
    NeedsStop(Settled),
    /// It did not.
    Refused(Refusal),
}

/// How frames go between the two boards.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Protection {
    /// Open.
    Open,
    /// Under this pairwise CCMP-128 key.
    Sealed(Key),
}

/// The scenario's keys, which every board holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Key {
    /// The first.
    First,
    /// The one after it.
    Second,
    /// A group's.
    Third,
    /// Another group's.
    Fourth,
}

/// How the frames of a [`Send`] follow each other.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Pace {
    /// As soon as the port takes the next.
    #[default]
    AtOnce,
    /// The next is there so many microseconds behind the last.
    Every {
        /// The microseconds.
        micros: u16,
    },
}

/// Send `frames` frames to peer `to`, numbered from `first`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Send {
    /// The peer's number.
    pub to: u8,
    /// The number of the first.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
    /// How they follow each other.
    pub pace: Pace,
}

/// How the chains of one [`Send`] settled: a frame each, or an aggregate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Settled {
    /// The handler had counted the chain's end.
    pub by_interrupt: u16,
    /// It had not.
    pub otherwise: u16,
    /// The chains that were aggregates.
    pub aggregates: u16,
    /// The frames that the peer acknowledged.
    pub acknowledged: u16,
    /// The chains that the peer did not answer, or that ended some other way.
    pub unanswered: u16,
    /// The frames that the engine told as lost: of [`Rate::Ofdm24M`] every unanswered one, which goes
    /// once.
    pub lost: u16,
    /// Of them, those that it left behind: they had gone under an agreement that ended.
    pub left_behind: u16,
}

/// What became of a [`Send`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Sent {
    /// Every frame went and settled.
    Sent(Settled),
    /// Not every frame settled within the bound: what did.
    Hung(Settled),
    /// The port asked for its stop.
    NeedsStop(Settled),
    /// Nothing was sent.
    Refused(Refusal),
}

/// The rate of a board's data frames.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Rate {
    /// OFDM at 24 Mb/s: each boot's.
    #[default]
    Ofdm24M,
    /// HT at MCS 7, 20 MHz, the long guard interval.
    HtMcs7,
    /// OFDM at 24 Mb/s behind an RTS, a frame [`RTS_ATTEMPTS`] times at the most.
    Ofdm24MBehindRts,
}

/// The attempts of a frame at [`Rate::Ofdm24MBehindRts`].
pub const RTS_ATTEMPTS: u8 = 4;

/// Send the data frames from now on at `rate`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SetRate {
    /// The rate.
    pub rate: Rate,
}

/// What became of a [`SetRate`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RateSet {
    /// It is the rate.
    Set,
    /// It is not.
    Refused(Refusal),
}

/// Forward the frames of peer zero to peer one and those of peer one to peer zero, each out of the
/// buffer it came in, with a new Ethernet header: this board's access point as its source. Until
/// [`EndRelay`] they are the counts' of [`Relayed`] alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Relay {}

/// What became of a [`Relay`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Relays {
    /// It forwards.
    Relays,
    /// It does not.
    Refused(Refusal),
}

/// Forward no more once what came has gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct EndRelay {}

/// The frames of one peer that were forwarded to the other.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Forwarded {
    /// The frames that came.
    pub came: u16,
    /// Of them, those that went on out of the buffer they came in.
    pub exchanged: u16,
    /// Those whose payload lay elsewhere, copied into a buffer of the transmit side.
    pub copied: u16,
    /// Those that found no place to wait in.
    pub dropped: u16,
}

/// What came of the forwarding.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Relayed {
    /// Nothing waits any more.
    Ended {
        /// The frames of peer zero, and those of peer one.
        of: [Forwarded; 2],
        /// The chains of both ways, a frame each.
        settled: Settled,
    },
    /// Some waited still at the bound.
    Hung,
    /// It was not asked for, or the radio is down.
    Refused(Refusal),
}

/// Take the counts of what was received, which begin anew.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Take {}

/// What the engine gave of one peer since the counts were taken last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct FromPeer {
    /// Its frames, each octet as it was sent.
    pub whole: u16,
    /// Its frames with another header or payload.
    pub mismatched: u16,
    /// The number of the last whole frame.
    pub last: Option<u16>,
    /// The whole frames whose number is not above the last one's.
    pub behind: u16,
}

/// The DELBAs that came of a station's access point.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Torn {
    /// How many.
    pub times: u16,
    /// The last one's reason code.
    pub reason: Option<u16>,
    /// Those whose Initiator says that the recipient of the data sent it.
    pub by_recipient: u16,
}

/// The beacons of one network, by their Timestamps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Beacons {
    /// How many came.
    pub heard: u16,
    /// Those whose Timestamp was above the last one's.
    pub risen: u16,
    /// The first one's Timestamp, in microseconds, and the last one's.
    pub stamps: Option<(u64, u64)>,
}

impl Beacons {
    /// None came.
    pub const NONE: Self = Self {
        heard: 0,
        risen: 0,
        stamps: None,
    };

    /// One came, stamped `micros`.
    pub fn heard(&mut self, micros: u64) {
        self.heard = self.heard.saturating_add(1);
        self.stamps = Some(match self.stamps {
            None => (micros, micros),
            Some((first, last)) => {
                if micros > last {
                    self.risen = self.risen.saturating_add(1);
                }
                (first, micros)
            }
        });
    }
}

/// What was received since the counts were taken last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Received {
    /// Of each peer, by its number.
    pub from: [FromPeer; PEERS],
    /// To the group, of the station's access point.
    pub group: FromPeer,
    /// The Probe Responses of the network [`SSID`] that the station's interface was given.
    pub probe_responses: u16,
    /// The beacons of that network that it was given.
    pub beacons: Beacons,
    /// The DELBAs of its access point.
    pub torn: Torn,
    /// The frames that the engine lent, which were read where the hardware wrote them.
    pub lent: u16,
    /// Those that it gave to be copied.
    pub copied: u16,
    /// The data frames that it refused as an earlier key's.
    pub earlier_key: u16,
    /// Those that it refused for another reason.
    pub refused: u16,
    /// Whether the port asks for its stop.
    pub needs_stop: bool,
}

/// What became of a [`Take`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Taken {
    /// The counts.
    Taken(Received),
    /// The radio is not up.
    Refused(Refusal),
}

/// Stop the radio: the next [`BringUp`] starts it again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stop {}

/// What a stop came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stopped {
    /// The radio is stopped.
    Stopped {
        /// Whether every buffer and every unit was home behind it.
        home: bool,
        /// The services of the ring in the run.
        services: u32,
        /// Whether the ring's walk ended with an anomaly.
        anomaly: bool,
    },
    /// It was not up.
    Refused(Refusal),
}

/// Ask how this start found the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskStart {}

/// The modem's clocks as the program found them, before anything of its own touched the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Started {
    /// `HP_SYS_CLKRST.MODEM_CONF`: the modem's source and its reset.
    pub modem_conf: u32,
    /// `MODEM_SYSCON.CLK_CONF1`: the gates of the MAC and the baseband; none where the modem's bus
    /// is closed, and nothing behind it was read.
    pub clk_conf1: Option<u32>,
}

/// End the program in the middle of a stream: the answer goes behind so many whole frames more, and
/// the program ends right behind it, its radio running. A stream that ends before that leaves the
/// board waiting for a frame, and no request is answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct End {
    /// How.
    pub way: Way,
    /// The frames.
    pub behind: u16,
}

/// How a program ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    /// It restarts the chip.
    Restart,
    /// By a CPU exception: an instruction that is none.
    Trapped,
}

/// What became of an [`End`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Ending {
    /// The frames came, and the program ends.
    Ends,
    /// It goes on.
    Refused(Refusal),
}

/// Why a request was answered without acting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Refusal {
    /// The radio is not up.
    NotUp,
    /// It is up already.
    AlreadyUp,
    /// A step failed: the next boot tries again.
    StepFailed,
    /// The address is no station's.
    Address,
    /// The board has no peer of that number.
    Peer,
    /// The build has no interface of that role.
    Role,
    /// The access point has no group.
    NoGroup,
    /// The peer is linked already.
    Linked,
    /// The peer is not linked.
    NotLinked,
    /// No agreement has such a window.
    Window,
    /// The peer has no key to renew.
    NoKey,
    /// The last key's write waits still.
    KeyWaits,
    /// No frame, or more than [`MOST_FRAMES`].
    Frames,
}

oer_protocols_hil_agent::service! {
    /// The requests: the radio's level answers each.
    pub enum Request (sessions = false, observer = Observer, commands = Command) {
        BringUp(BringUp) => command bring_up,
        Join(Join) => command join,
        StartBss(StartBss) => command start_bss,
        HearGroup(HearGroup) => command hear_group,
        SendGroup(SendGroup) => command send_group,
        Probe(Probe) => command probe,
        Renew(Renew) => command renew,
        Agree(Agree) => command agree,
        Leave(Leave) => command leave,
        Send(Send) => command send,
        SetRate(SetRate) => command set_rate,
        Relay(Relay) => command relay,
        EndRelay(EndRelay) => command end_relay,
        Take(Take) => command take,
        Stop(Stop) => command stop,
        AskStart(AskStart) => observe ask_start,
        End(End) => command end,
    }
}

#[cfg(test)]
mod tests;
