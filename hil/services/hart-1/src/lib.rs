#![no_std]
#![forbid(unsafe_code)]
//! The HIL hart-1 service: the two harts of the device wake each other's tasks as often
//! as the host asks, hart 0 reads past the data cache while hart 1 polls a word of the
//! same memory, both wait for the same instants, hart 1's runs end and begin again, both harts trap at one instant, a line
//! without a handler raises an interrupt, hart 1 locks with hart 0 stopped, and
//! hart 1 stops answering when it is told to.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_hil_protocol::messages! {
    endpoint Cross = "hart-1/cross" => Crossed;
    endpoint Miss = "hart-1/miss" => Missed;
    endpoint Clock = "hart-1/clock" => Clocked;
    endpoint Walk = "hart-1/walk" => Walked;
    endpoint Copy = "hart-1/copy" => Copied;
    endpoint Upkeep = "hart-1/upkeep" => Kept;
    endpoint Whole = "hart-1/whole" => Wrote;
    endpoint Wait = "hart-1/wait" => Waited;
    endpoint Runs = "hart-1/runs" => Ran;
    endpoint Looks = "hart-1/looks" => Looked;
    endpoint Stray = "hart-1/stray" => Strayed;
    endpoint TrapBoth = "hart-1/trap" => Trapping;
    endpoint Lock = "hart-1/lock" => Locking;
    endpoint Hang = "hart-1/hang" => Hanging;
    topic Crossed = "hart-1/crossed";
    topic Missed = "hart-1/missed";
    topic Clocked = "hart-1/clocked";
    topic Walked = "hart-1/walked";
    topic Copied = "hart-1/copied";
    topic Kept = "hart-1/kept";
    topic Wrote = "hart-1/wrote";
    topic Waited = "hart-1/waited";
    topic Ran = "hart-1/ran";
    topic Looked = "hart-1/looked";
    topic Strayed = "hart-1/strayed";
    topic Trapping = "hart-1/trapping";
    topic Locking = "hart-1/locking";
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
    /// As every image has it.
    Image,
    /// Round robin, a bus held until its fetch ends: the one the vendor calls the safest.
    Held,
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
    /// The memory of both.
    pub lies: Lies,
}

/// Where the word that hart 1 polls and the memory that hart 0 reads lie.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Lies {
    /// Behind the data cache, both.
    Psram,
    /// One of them not: the run asks nothing of the cache.
    Elsewhere,
}

/// Both harts read the system timer's counter without rest, hart 0 `reads` times and hart 1
/// for as long as it does.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Clock {
    pub reads: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Clocked {
    pub hart0: ReadBy,
    pub hart1: ReadBy,
}

/// What a hart read of the counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadBy {
    pub reads: u32,
    /// Those that no round verified: their floor was taken, as every clock of ours does.
    pub unverified: u32,
    /// Those before the hart's own last.
    pub back: u32,
    /// Those before one that the other hart had finished when this began.
    pub behind: u32,
    /// Those after what the hart's cycles since its last say the counter had reached.
    pub ahead: u32,
    pub longest_cycles: u32,
}

/// What hart 1 does while hart 0 walks its memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Other {
    Rests,
    /// It walks a memory of its own, as large.
    Walks,
}

/// Hart 0 walks its memory as for [`Miss`], in the image's arbitration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Walk {
    pub other: Other,
    /// At most [`MOST_READS`].
    pub reads: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Walked {
    pub hart0: WalkBy,
    /// None: it rested.
    pub hart1: Option<WalkBy>,
    /// Hart 0's memory; hart 1's lies behind it in the same static.
    pub lies: Lies,
}

/// A hart's walk.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WalkBy {
    pub reads: u32,
    pub longest_cycles: u32,
    /// The whole walk.
    pub cycles: u64,
}

/// Both harts write the whole PSRAM at once and each reads what the other wrote, the
/// program's own place among it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Whole {
    /// The bits in which each word differs from its place's own pattern: a mix and its
    /// complement have every bit of the memory hold both its values.
    pub mix: u32,
    pub spoil: Spoil,
}

/// What is made wrong on purpose between the writing and the reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Spoil {
    Nothing,
    /// One bit of the word at [`Wrote::program`], which hart 1 reads. The pass ends there: a
    /// memory that is wrong is given no copy of the program.
    OneWord,
}

/// What was read. The memory from `begin` to `end` was written and read, but for the
/// program's place, `begin` to `program`, where [`Self::own`] is not its length.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Wrote {
    pub begin: u32,
    pub program: u32,
    pub end: u32,
    /// The octets of the program's place that were written and read.
    pub own: u32,
    pub hart0: Wrong,
    pub hart1: Wrong,
    /// The whole pass, by hart 0's counter.
    pub cycles: u64,
}

/// The words that a hart read otherwise than they were written.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Wrong {
    pub words: u32,
    /// The first of them, what was read and what was due.
    pub at: u32,
    pub read: u32,
    pub due: u32,
}

/// How far a wait's instant lies after the one before it.
pub const NEXT_MICROS: core::ops::RangeInclusive<u32> = 20..=2_000;
/// A wait that ends so long after its instant was woken by something else than its alarm, or
/// by one that came late.
pub const LATE_MICROS: u32 = 100;

/// Both harts wait at one time for the same instants, drawn from `seed`, each
/// [`NEXT_MICROS`] after the one before.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Wait {
    pub together: Together,
    /// The waits of each waiter.
    pub rounds: u32,
    pub seed: u32,
}

/// The waiters of each hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Together {
    /// A wait whose alarm does not come has nothing else to end it on hart 1.
    One,
    Eight,
}

/// Every wait ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Waited {
    pub hart0: WaitsBy,
    pub hart1: WaitsBy,
}

/// A hart's waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WaitsBy {
    pub waits: u32,
    /// Those that ended before their instant.
    pub early: u32,
    /// Those that ended [`LATE_MICROS`] after it or later.
    pub late: u32,
    pub latest_micros: u32,
}

/// Hart 1's run is ended and begun again `rounds` times. In each it answers questions, asks
/// some and waits by its timer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Runs {
    pub rounds: u32,
}

/// Every run ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Ran {
    pub rounds: u32,
    /// The answers that were not their question's.
    pub wrong: u32,
    /// The words of hart 1's own that were not zero before the first run.
    pub set: u32,
    /// The runs after which a word of hart 1's own was not as before the first.
    pub differing: u32,
    /// Of the first of them: how many words, which, and what it was and is.
    pub words: u32,
    pub at: u32,
    pub was: u32,
    pub is: u32,
    /// The longest run, from its begin to its end taken.
    pub slowest_micros: u32,
    pub took_micros: u32,
}

/// Hart 1 has `rounds` runs that do nothing, and hart 0 looks for the end of each without
/// rest, not woken.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Looks {
    pub rounds: u32,
}

/// Every run ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Looked {
    pub rounds: u32,
    /// The times hart 0 looked.
    pub looks: u64,
    pub slowest_micros: u32,
    pub took_micros: u32,
}

/// A line that the program's table has no row for raises an interrupt on the hart, whose
/// source stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stray {
    pub hart: Which,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Which {
    Hart0,
    Hart1,
}

/// How often the line is opened.
pub const OPENED: u32 = 2;

/// The hart went on after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Strayed {
    /// How often the line was found closed, of [`OPENED`] times that it was opened.
    pub closed: u32,
    /// The first line of the hart that is marked as raised without a row.
    pub line: u8,
    /// How many more are.
    pub others: u32,
}

/// Both harts execute an illegal instruction at one instant, a little later.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TrapBoth;

/// They are told to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Trapping;

/// Hart 1 traps, stops hart 0 as every exception's handler does, and traps again inside the
/// handler, which locks it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Lock;

/// It is told to: the device is gone a tenth of a second later.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Locking;

/// Hart 1 keeps its executor for good.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hang;

/// It is told to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hanging;

/// The DMA controller copies [`COPIED`] octets from memory to memory, and the harts do as
/// asked meanwhile.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Copy {
    pub way: Way,
    pub harts: Harts,
}

/// Where the controller copies from and to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    SramToPsram,
    PsramToSram,
    WithinPsram,
}

/// What the harts do while the controller copies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Harts {
    /// Hart 0 waits for its end, and hart 1 sleeps.
    Rest,
    /// Hart 0 walks [`COPY_READS`], as [`Walk`] has it.
    Hart0Walks,
    /// Both walk.
    BothWalk,
}

/// The octets of a copy.
pub const COPIED: u32 = 512 * 4_032;
/// The reads of hart 0's walk beside a copy, one of each line: it ends before the copy does.
pub const COPY_READS: u32 = 2_048;
/// The words that hart 0 has in the cache when the controller writes over them.
pub const HELD: u32 = 384;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Copied {
    pub hart0: Option<WalkBy>,
    pub hart1: Option<WalkBy>,
    /// What the controller copied while hart 0 walked, or the whole copy, and the cycles
    /// of that time.
    pub octets: u32,
    pub cycles: u64,
    /// Whether it copied still when hart 0's walk was over.
    pub outlasted: bool,
    pub end: CopyEnd,
    /// Of [`HELD`] words of a memory behind the cache, those read as they were before the
    /// copy, with no drop of their lines.
    pub stale: u32,
    /// The words read otherwise than copied, behind the drop.
    pub wrong: u32,
    /// The words of the two lines beside the memory that changed.
    pub beside: u32,
    pub lies: Lies,
}

/// How a copy ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum CopyEnd {
    Whole,
    /// The controller raised an error of a node or of its data.
    Faulted,
    /// It did not come.
    Never,
}

/// The data cache does one work over a memory, [`UPKEEPS`] times.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Upkeep {
    pub work: Work,
    /// Whole lines of the cache, at most [`MOST_KEPT`].
    pub octets: u32,
    /// What hart 0 does meanwhile.
    pub hart0: Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Work {
    /// No work: what follows it costs by itself.
    None,
    /// Lines that hart 0 wrote are written back.
    WriteBackWritten,
    /// Lines that hold what the memory holds are.
    WriteBackClean,
    /// Lines are dropped.
    Drop,
}

pub const UPKEEPS: u32 = 64;
pub const MOST_KEPT: u32 = 16_384;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Kept {
    /// The works that were done, and the cycles of the shortest and the longest.
    pub done: u32,
    pub least_cycles: u32,
    pub longest_cycles: u32,
    /// The loads that began while a work ran.
    pub loads: WalkBy,
}

/// The reason of the program that ends since hart 1 did not answer in time.
pub const SILENT: &str = "hart-1-silent";
/// The reason of the program that ends since a run did not end in time.
pub const STUCK: &str = "wakes-stuck";

oer_protocols_hil_agent::service! {
    /// The requests of the hart-1 service.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        Cross(Cross) => command cross,
        Miss(Miss) => command miss,
        Clock(Clock) => command clock,
        Walk(Walk) => command walk,
        Copy(Copy) => command copy,
        Upkeep(Upkeep) => command upkeep,
        Whole(Whole) => command whole,
        Wait(Wait) => command wait,
        Runs(Runs) => command runs,
        Looks(Looks) => command looks,
        Stray(Stray) => command stray,
        TrapBoth(TrapBoth) => command trap,
        Lock(Lock) => command lock,
        Hang(Hang) => command hang,
    }
}
