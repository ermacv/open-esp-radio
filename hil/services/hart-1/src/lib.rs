#![no_std]
#![forbid(unsafe_code)]
//! The HIL hart-1 service: the two harts of the device wake each other's tasks as often
//! as the host asks, and hart 1 stops answering when it is told to.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_hil_protocol::messages! {
    endpoint Cross = "hart-1/cross" => Crossed;
    endpoint Hang = "hart-1/hang" => Hanging;
    topic Crossed = "hart-1/crossed";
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

/// Hart 1 keeps its executor for good.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hang;

/// It is told to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hanging;

/// The reason of the program that ends since hart 1 did not answer in time.
pub const SILENT: &str = "hart-1-silent";
/// The reason of the program that ends since a run of questions did not end in time.
pub const STUCK: &str = "wakes-stuck";

oer_protocols_hil_agent::service! {
    /// The requests of the hart-1 service.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        Cross(Cross) => command cross,
        Hang(Hang) => command hang,
    }
}
