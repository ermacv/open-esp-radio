#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of the Wi-Fi port: a board that runs the ESP32-S31's port sends frames to
//! another that does, and says what became of each.
//!
//! The two boards run one image (`esp32s31-port`). Each is a station whose BSS is the other: a
//! frame goes as from an access point, from the DS, so that the receiver's rule admits it. The host
//! names the peers to each other and decides.
//!
//! A chain is counted by how its end was found. The MAC's handler counts the ends that it saw; a
//! chain settled after its own end was counted is [`Settled::by_interrupt`], one settled by another
//! look at the port is [`Settled::otherwise`].

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The octets behind a frame's header, and its CCMP header when it is sealed: LLC/SNAP, the
/// frame's number, and a pattern of both.
pub const BODY: usize = 200;
/// The most frames one [`Send`] goes with, so that its answer comes within the console's patience.
pub const MOST_FRAMES: u16 = 200;

/// The body of frame `number`.
#[must_use]
pub fn body(number: u16) -> [u8; BODY] {
    let [low, high] = number.to_le_bytes();
    let mut at = 0_u8;
    [(); BODY].map(|()| {
        let here = at;
        at = at.wrapping_add(1);
        match here {
            0 | 1 => 0xaa,
            2 => 0x03,
            3..=5 => 0,
            // The local experimental EtherType, 88b5.
            6 => 0x88,
            7 => 0xb5,
            8 => low,
            9 => high,
            _ => here.wrapping_add(low),
        }
    })
}

oer_protocols_hil_protocol::messages! {
    endpoint BringUp = "port/bring-up" => BroughtUp;
    topic BroughtUp = "port/brought-up";
    endpoint Listen = "port/listen" => Listening;
    topic Listening = "port/listening";
    endpoint Send = "port/send" => Sent;
    topic Sent = "port/sent";
    endpoint Take = "port/take" => Taken;
    topic Taken = "port/taken";
    endpoint Stop = "port/stop" => Stopped;
    topic Stopped = "port/stopped";
}

/// Start the radio over the port.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BringUp {}

/// What a start came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BroughtUp {
    /// The radio runs.
    Up {
        /// The board's own address.
        station: [u8; 6],
        /// The octets of the port, in the place where it stays.
        port_octets: u32,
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

/// Be a member of the BSS of `peer`, with frames open or sealed by one key.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Listen {
    /// The other board.
    pub peer: [u8; 6],
    /// How frames go between the two.
    pub protection: Protection,
}

/// How frames go between the two boards.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Protection {
    /// Open.
    Open,
    /// Under this pairwise CCMP-128 key. A key that is there is removed first.
    Sealed(Key),
}

/// The scenario's two keys, which both boards hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Key {
    /// The first.
    First,
    /// The one after it.
    Second,
}

/// What became of a [`Listen`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Listening {
    /// The rule and the key are the MAC's.
    Set,
    /// They were not written.
    Refused(Refusal),
}

/// Send `frames` frames to the peer, one behind another, numbered from `first`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Send {
    /// The number of the first.
    pub first: u16,
    /// How many, [`MOST_FRAMES`] at the most.
    pub frames: u16,
}

/// How the chains of one [`Send`] settled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Settled {
    /// The handler had counted the chain's end.
    pub by_interrupt: u16,
    /// It had not.
    pub otherwise: u16,
    /// The peer acknowledged the frame.
    pub acknowledged: u16,
    /// It did not.
    pub unanswered: u16,
    /// The chain ended some other way.
    pub ended_otherwise: u16,
}

/// What became of a [`Send`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Sent {
    /// Every frame went and settled.
    Sent(Settled),
    /// A frame did not settle within its bound: what settled before it.
    Hung(Settled),
    /// The port asked for its stop.
    NeedsStop(Settled),
    /// Nothing was sent.
    Refused(Refusal),
}

/// Take the counts of what was received, which begin anew.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Take {}

/// What the port's rounds handed since the counts were taken last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Received {
    /// The rounds.
    pub rounds: u32,
    /// The peer's frames, each octet of the body as it was sent.
    pub whole: u16,
    /// The peer's frames with another body.
    pub mismatched: u16,
    /// Those of [`Self::whole`] that the port said a key of ours opened.
    pub verified: u16,
    /// The peer's frames that the port told as an earlier key's, which nobody read.
    pub earlier_key: u16,
    /// Frames of others that the rule admits.
    pub others: u16,
    /// The number of the last whole frame.
    pub last: Option<u16>,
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
    /// No peer was named.
    NoPeer,
    /// No frame, or more than [`MOST_FRAMES`].
    Frames,
}

oer_protocols_hil_agent::service! {
    /// The port's requests: the radio's level answers each.
    pub enum Request (sessions = false, observer = Observer, commands = Command) {
        BringUp(BringUp) => command bring_up,
        Listen(Listen) => command listen,
        Send(Send) => command send,
        Take(Take) => command take,
        Stop(Stop) => command stop,
    }
}

#[cfg(test)]
mod tests;
