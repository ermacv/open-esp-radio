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
    endpoint Rest = "light-sleep/rest" => Going;
    endpoint AskRest = "light-sleep/rested" => Rested;
    topic Going = "light-sleep/going";
    topic Record = "light-sleep/record-is";
    topic Rested = "light-sleep/rested-is";
}

/// Take the console off USB, the harts to the crystal and the PSRAM out of its clocks, sleep, and put all of it
/// back. A pattern is written to the PSRAM before each sleep and read behind it, as for [`Rest`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Sleep {
    /// How often; with none the console goes and comes back, and no sleep is between.
    pub times: u16,
    /// The time to the target of each, in milliseconds.
    pub for_ms: u32,
    pub how: How,
    /// An alarm of the system timer armed ahead of each sleep, so many milliseconds from there; none armed where it
    /// is none.
    pub alarm_ms: Option<u32>,
}

/// How deep a sleep goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum How {
    /// The harts stall and all else stands as awake, on their PLL and with the PSRAM's clocks.
    Shallow,
    /// The PLLs and the crystal off, from the harts' crystal and with the PSRAM out of its clocks.
    Deep,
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
    /// The words of the pattern ([`PATTERN_WORDS`]) that were not as they were written, in all sleeps.
    pub wrong: u32,
    /// How long the 480 MHz PLL took to calibrate behind the last that ended, in microseconds.
    pub pll_us: u32,
    /// What the system timer was given back behind the last, in microseconds.
    pub given_us: u32,
    /// How often the alarm of [`Sleep::alarm_ms`] came in all turns. It is looked for a while behind each.
    pub alarms: u16,
    /// The least and the most that one came from the end of its sleep, before or behind, in microseconds.
    pub alarm_after_us: Option<[u32; 2]>,
}

/// Take the console off USB, take the PSRAM out of its clocks and back so often, with no sleep, and put the
/// console back. Before each turn the program writes [`PATTERN_WORDS`] anew and behind it reads them: four times what the data cache
/// holds, so most of them come from the die, and those written last are dirty in the cache as the clocks go.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rest {
    pub times: u16,
    /// How long the PSRAM has no clock each time, in milliseconds.
    pub for_ms: u32,
}

/// 256 KiB.
pub const PATTERN_WORDS: usize = 65_536;

/// Ask for the record of the last [`Rest`], of this start or one before.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskRest;

/// What was done of the last [`Rest`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rested {
    /// None where the memory holds no record.
    pub last: Option<Turns>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Turns {
    pub asked: u16,
    pub for_ms: u32,
    /// The turns that were begun, and those whose clocks were back and whose pattern was read.
    pub begun: u16,
    pub ended: u16,
    /// Of those, in which the PSRAM kept its clocks: something was not quiet.
    pub refused: u16,
    /// The words that were not as they were written, in all turns.
    pub wrong: u32,
    /// The shortest and the longest from the ask to the return, in microseconds: the time without a clock
    /// and the way there and back.
    pub shortest_us: u32,
    pub longest_us: u32,
}

/// Take the console off USB, take the PSRAM out of its clocks and back so often, with no sleep, and put the
/// console back. Before each turn the program writes [`PATTERN_WORDS`] anew and behind it reads them: four times what the data cache
/// holds, so most of them come from the die, and those written last are dirty in the cache as the clocks go.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rest {
    pub times: u16,
    /// How long the PSRAM has no clock each time, in milliseconds.
    pub for_ms: u32,
}

/// 256 KiB.
pub const PATTERN_WORDS: usize = 65_536;

/// Ask for the record of the last [`Rest`], of this start or one before.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskRest;

/// What was done of the last [`Rest`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rested {
    /// None where the memory holds no record.
    pub last: Option<Turns>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Turns {
    pub asked: u16,
    pub for_ms: u32,
    /// The turns that were begun, and those whose clocks were back and whose pattern was read.
    pub begun: u16,
    pub ended: u16,
    /// Of those, in which the PSRAM kept its clocks: something was not quiet.
    pub refused: u16,
    /// The words that were not as they were written, in all turns.
    pub wrong: u32,
    /// The shortest and the longest from the ask to the return, in microseconds: the time without a clock
    /// and the way there and back.
    pub shortest_us: u32,
    pub longest_us: u32,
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
        Rest(Rest) => command rest,
        AskRest(AskRest) => command ask_rest,
    }
}
