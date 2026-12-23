#![no_std]
#![forbid(unsafe_code)]
//! The HIL hart-1 service: the two harts of the device wake each other's tasks as often
//! as the host asks, hart 0 reads past the data cache while hart 1 polls a word of the
//! same memory, and hart 1 stops answering when it is told to.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_hil_protocol::messages! {
    endpoint Cross = "hart-1/cross" => Crossed;
    endpoint Miss = "hart-1/miss" => Missed;
    endpoint Hang = "hart-1/hang" => Hanging;
    topic Crossed = "hart-1/crossed";
    topic Missed = "hart-1/missed";
    topic Hanging = "hart-1/hanging";
}

/// Each hart asks the other `rounds` questions, one after the other's answer, both at
/// the same time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Cross {
    pub rounds: u32,
}

/// Every question was answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Crossed {
    /// The wakes of hart 0's tasks by hart 1.
    pub to_hart0: u32,
    /// The wakes of hart 1's tasks by hart 0.
    pub to_hart1: u32,
    /// The questions whose answer was not theirs.
    pub wrong: u32,
    /// Hart 0's longest question, from asked to answered.
    pub slowest0_micros: u32,
    /// Hart 1's longest.
    pub slowest1_micros: u32,
    /// All of them.
    pub took_micros: u32,
}

/// How the data cache picks among the buses that wait for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Arbitration {
    /// As every image has it: round robin, a bus held until its fetch ends.
    Safe,
    /// As the vendor's loader leaves it: random.
    Random,
}

/// Hart 0 reads one word of every line of a memory twice the data cache's size, so often
/// that it reads [`Miss::reads`] of them, while hart 1 polls a word of the PSRAM.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Miss {
    pub arbitration: Arbitration,
    /// At most [`MOST_READS`].
    pub reads: u32,
}

/// The most reads of one request.
pub const MOST_READS: u32 = 65_536;

/// Hart 0 read them all.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Missed {
    pub reads: u32,
    /// The longest of them.
    pub longest_cycles: u32,
    /// The whole run, by the hart's counter and by the clock.
    pub cycles: u64,
    pub took_micros: u32,
    /// How many cycles hart 1 polled its word.
    pub polled_cycles: u64,
    /// Where hart 1's word lies, and where hart 0's memory begins.
    pub polled: u32,
    pub walked: u32,
}

/// Hart 1 keeps its executor for good.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hang;

/// It is told to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hanging;

/// The reason of the program that ends since hart 1 did not answer in time.
pub const SILENT: &str = "hart-1-silent";
/// The reason of the program that ends since a run did not end in time.
pub const STUCK: &str = "wakes-stuck";

oer_protocols_hil_agent::service! {
    /// The requests of the hart-1 service.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        Cross(Cross) => command cross,
        Miss(Miss) => command miss,
        Hang(Hang) => command hang,
    }
}
