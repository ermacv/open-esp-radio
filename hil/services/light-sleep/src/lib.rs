#![no_std]
#![forbid(unsafe_code)]
//! The HIL light-sleep service: the chip is asked to sleep so often and so long. Its answer comes
//! before the first sleep; the console is off USB through all of them, and what was done lies in
//! the memory that a reset keeps, which a program behind a reset tells too.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint Sleep = "light-sleep/sleep" => Going;
    endpoint AskRecord = "light-sleep/record" => Record;
    topic Going = "light-sleep/going";
    topic Record = "light-sleep/record-is";
}

/// Take the console off USB, sleep, and put the console back.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Sleep {
    /// How often; with none the console goes and comes back, and no sleep is between.
    pub times: u16,
    /// The time to the target of each, in milliseconds.
    pub for_ms: u32,
}

/// The console goes [`LEAVES_MS`] from here.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Going;

/// How long this answer has to leave before the console goes.
pub const LEAVES_MS: u32 = 200;

/// Ask for the record of the last [`Sleep`], of this start or one before.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskRecord;

/// What was done of the last [`Sleep`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Record {
    /// None where the memory holds no record.
    pub last: Option<Last>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Last {
    pub asked: u16,
    /// The sleeps that were begun, and those that ended: one less where a sleep did not.
    pub begun: u16,
    pub ended: u16,
    /// Of those that ended.
    pub woke: u16,
    pub refused: u16,
    /// How the last that ended did.
    pub outcome: Option<Ended>,
    /// The shortest and the longest that ended, in steps of the slow clock.
    pub shortest: u32,
    pub longest: u32,
    /// The slow clock's rate as the bootstrap measured it, in hertz.
    pub slow_hz: u32,
}

/// How a sleep ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Ended {
    /// The power unit's word of the causes.
    Woke(u32),
    Refused(u32),
    /// The power unit told nothing by the bound of the request.
    NoOutcome,
    /// Nothing was asked of it: the target lay too near, or beyond the counter.
    NotAsked,
}

oer_protocols_host_link_device::service! {
    /// The requests of the light-sleep service.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Sleep(Sleep) => command sleep,
        AskRecord(AskRecord) => command ask_record,
    }
}
