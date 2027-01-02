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
    endpoint Both = "light-sleep/both" => Going;
    endpoint AskBoth = "light-sleep/both-did" => BothDid;
    topic Going = "light-sleep/going";
    topic Record = "light-sleep/record-is";
    topic Rested = "light-sleep/rested-is";
    topic BothDid = "light-sleep/both-did-is";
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
    /// The lowest and the highest rate of the slow clock that was measured ahead of a sleep, in hertz.
    pub slow_hz: Option<[u32; 2]>,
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

/// Have both harts work, and the chip sleep deeply between, off USB as for [`Sleep`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Both {
    pub what: What,
    pub times: u16,
    /// The longest sleep, in milliseconds.
    pub for_ms: u32,
}

/// What hart 1 does, and hart 0 beside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum What {
    /// Hart 1 writes its words of the PSRAM ahead of each sleep, and reads them behind it.
    Pattern,
    /// A wait of hart 1 falls due in the middle of each sleep.
    DueWithin,
    /// A wait of hart 1 falls due a minute ahead, and is let go behind each sleep.
    DueFar,
    /// Hart 1 works three of each ten milliseconds and hart 0 seven of each eleven, and the chip sleeps where both rest.
    Turns,
    /// Hart 0 wakes a task of hart 1 right ahead of its question, and that task wakes one of hart 0 as its last word before hart 1 rests. Each
    /// sixteenth time the chip sleeps.
    Wakes,
}

/// Ask what was done of the last [`Both`], of this boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskBoth;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BothDid {
    /// The turns that were begun and ended.
    pub turns: u32,
    /// The sleeps, and the time in them by the system timer.
    pub slept: u32,
    pub slept_us: u64,
    /// How often hart 1 was held, did not rest or had work, and was held while a task of hart 0 had been woken.
    pub held: u32,
    pub busy: u32,
    pub woken: u32,
    /// Hart 1 was held with a task of its own that was woken before, and hart 0 went to sleep over one of its own.
    pub lost: [u32; 2],
    /// The words of hart 1 that were not as it had written them.
    pub wrong: u32,
    /// How often a wait of hart 1's that was due came, and the latest behind the sleep's end; in [`What::Turns`] the latest behind its
    /// own time. In microseconds.
    pub came: u32,
    pub late_us: u32,
    /// From the question to its answer, in microseconds: the longest.
    pub answer_us: u32,
    /// Hart 1 was held while it worked.
    pub overlaps: u32,
    /// The time that hart 1 worked, and that the whole took, in microseconds.
    pub worked_us: u64,
    pub took_us: u64,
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
        Both(Both) => command both,
        AskBoth(AskBoth) => command ask_both,
    }
}
