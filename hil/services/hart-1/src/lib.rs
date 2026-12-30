#![no_std]
#![forbid(unsafe_code)]
//! The HIL hart-1 service: the two harts of the device wake each other's tasks as often
//! as the host asks, hart 1 wakes the task of a level of hart 0, hart 0 reads past the data cache while hart 1 polls a word of the
//! same memory, both wait for the same instants, hart 1's runs end and begin again, both harts trap at one instant, a line
//! without a handler raises an interrupt, hart 1 locks with hart 0 stopped, and
//! hart 1 stops answering when it is told to.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint Cross = "hart-1/cross" => Crossed;
    endpoint Window = "hart-1/window" => Windowed;
    endpoint Ring = "hart-1/ring" => Rung;
    endpoint RingBoth = "hart-1/ring-both" => RungBoth;
    endpoint Hold = "hart-1/hold" => Holding;
    endpoint Level = "hart-1/level" => Entered;
    endpoint Miss = "hart-1/miss" => Missed;
    endpoint Clock = "hart-1/clock" => Clocked;
    endpoint Walk = "hart-1/walk" => Walked;
    endpoint Copy = "hart-1/copy" => Copied;
    endpoint Upkeep = "hart-1/upkeep" => Kept;
    endpoint Text = "hart-1/text" => TextRan;
    endpoint Whole = "hart-1/whole" => Wrote;
    endpoint Wait = "hart-1/wait" => Waited;
    endpoint Runs = "hart-1/runs" => Ran;
    endpoint Looks = "hart-1/looks" => Looked;
    endpoint Stray = "hart-1/stray" => Strayed;
    endpoint TrapBoth = "hart-1/trap" => Trapping;
    endpoint Lock = "hart-1/lock" => Locking;
    endpoint Crash = "hart-1/crash" => Crashing;
    endpoint Hang = "hart-1/hang" => Hanging;
    topic Crossed = "hart-1/crossed";
    topic Windowed = "hart-1/windowed";
    topic Rung = "hart-1/rung";
    topic RungBoth = "hart-1/rung-both";
    topic Holding = "hart-1/holding";
    topic Entered = "hart-1/entered";
    topic Missed = "hart-1/missed";
    topic Clocked = "hart-1/clocked";
    topic Walked = "hart-1/walked";
    topic Copied = "hart-1/copied";
    topic Kept = "hart-1/kept";
    topic TextRan = "hart-1/texts";
    topic Wrote = "hart-1/wrote";
    topic Waited = "hart-1/waited";
    topic Ran = "hart-1/ran";
    topic Looked = "hart-1/looked";
    topic Strayed = "hart-1/strayed";
    topic Trapping = "hart-1/trapping";
    topic Locking = "hart-1/locking";
    topic Crashing = "hart-1/crashing";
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

/// Hart 0 reads and writes the words by which it reaches hart 1, and hart 1 reads its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Window;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Windowed {
    /// As the start left them, after a 1 was stored to hart 1's `msip`, and after a 0 was.
    pub before: Look,
    pub raised: Look,
    pub lowered: Look,
    /// The core-local timer's count as hart 1 read it, between two reads of hart 0: the least
    /// that it lies after the first, and the most that it lies after the last.
    pub after_first: i32,
    pub after_last: i32,
}

/// What both harts read of the doors' words at one time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Look {
    /// Hart 1 read its part.
    pub answered: bool,
    /// `msip` of hart 0, of hart 1 through the window, and of hart 1 as it reads it itself.
    pub own: u32,
    pub other: u32,
    pub theirs: u32,
    /// The four bytes of line 3, hart 1's as it reads them and hart 0's.
    pub line: u32,
    pub own_line: u32,
    /// The lines of hart 1 that read otherwise through the window than on hart 1.
    pub unlike: u32,
}

/// A door by which one hart enters the other.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Door {
    /// The hart's software interrupt, line 3.
    Msip,
    /// The pending byte of a line, in the hart's interrupt controller.
    Pend,
    /// A word of the chip, whose source is routed to the hart.
    FromCpu,
}

/// How the hart stands that is rung.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum State {
    /// In `wfi`, as an executor waits.
    Rests,
    /// In a task.
    Computes,
    /// In a handler below the door's.
    Below,
    /// In the door's own handler: it is rung twice a round.
    Inside,
    /// With its interrupts masked.
    Masked,
}

/// One hart rings the other `rounds` times, each after the end of the one before.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Ring {
    pub target: Which,
    pub door: Door,
    pub state: State,
    pub rounds: u32,
}

/// Cycles.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Span {
    pub least: u32,
    pub mean: u32,
    pub most: u32,
}

impl Span {
    /// Nothing was timed.
    pub const NONE: Self = Self {
        least: 0,
        mean: 0,
        most: 0,
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rung {
    pub rings: u32,
    /// The door's entries on the hart that was rung.
    pub entries: u32,
    /// The rings that no entry took within a millisecond.
    pub silent: u32,
    /// Those taken by a hart that could not have.
    pub early: u32,
    /// Those of a masked hart whose line did not pend.
    pub unseen: u32,
    /// The lines of both harts that were not as before.
    pub differing: u32,
    /// The other hart did not come to a round.
    pub stopped: bool,
    /// What the store takes its hart, and the read of the same word behind it.
    pub store: Span,
    pub read: Span,
    /// From before the store to the handler's first instruction; for [`State::Inside`] from the
    /// first handler's leave, and for [`State::Masked`] from before the mask was lifted.
    pub entered: Span,
}

/// Each hart rings the other `rounds` times at once, once or twice in a row, and pends a line of
/// its own between.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RingBoth {
    pub door: Door,
    pub rounds: u32,
    pub seed: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RungBoth {
    pub hart0: Half,
    pub hart1: Half,
}

/// What a hart gave and got.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Half {
    pub rings: u32,
    /// The rounds whose last ring the other hart did not take within a millisecond.
    pub lost: u32,
    /// Of those the ones that a second ring brought.
    pub found: u32,
    /// The pends of the hart's own line, and that line's entries.
    pub pends: u32,
    pub beside: u32,
    /// The lines of both harts that were not as before.
    pub differing: u32,
    /// The entries of its door.
    pub entries: u32,
    /// The longest wait for a ring to be taken, in cycles.
    pub slowest: u32,
    /// The waits of a ring by their length: below [`WAITED`] cycles, below twice that, and so on
    /// by twos; the last holds the rest.
    pub waits: [u32; 8],
    /// The same of the hart's own pends.
    pub own_waits: [u32; 8],
    /// The rings that waited longer than [`LONG`] cycles, those whose line pended then, by its
    /// controller, and the entries that the other hart had made of its own line meanwhile.
    pub long: u32,
    pub pending: u32,
    pub moved: u32,
}

/// How a hart is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Held {
    /// It stands, with its clock on.
    Stalled,
    /// The same, asked for while it waits for an interrupt.
    StalledAtRest,
    /// Its reset held, its clock off.
    Parked,
}

/// The first bound of [`Half::waits`].
pub const WAITED: u32 = 256;
/// A long wait of a ring.
pub const LONG: u32 = 3_000;

/// Hart 1 is held, hart 0 rings it, and the program ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hold {
    pub way: Held,
    pub door: Door,
}

/// It is told to: the program ends a moment later, by one of these words or by the store's fault.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Holding;

/// The store passed, and the hart took the ring once it ran again.
pub const RUNG_LATER: &str = "held-rung-later";
/// The hart at rest was told as stalled at once.
pub const REST_STALLED: &str = "rest-stalled";
/// It was told so once it was rung, and did not take the ring.
pub const REST_STALLED_WHEN_RUNG: &str = "rest-stalled-when-rung";
/// It took the ring, though it was asked to stand.
pub const REST_WENT_ON: &str = "rest-went-on";
/// It took no ring, and was not told as stalled.
pub const REST_UNTOLD: &str = "rest-untold";
/// The store passed, and the hart did not.
pub const RUNG_NEVER: &str = "held-rung-never";
/// The store passed, on a hart that does not run again.
pub const RUNG_PASSED: &str = "held-store-passed";
/// The hart could not be held.
pub const NOT_HELD: &str = "held-not";

/// Hart 1 asks the task of a level of hart 0 `rounds` questions, one after the other's
/// answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Level {
    pub rounds: u32,
}

/// Every question was answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Entered {
    /// The wakes of the level's task by hart 1.
    pub wakes: u32,
    /// The answers that name another instant than their question's.
    pub wrong: u32,
    /// From before the question to the task that has it: the longest and all together.
    pub longest_micros: u32,
    pub all_micros: u32,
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

/// The line that the program opens and has no row for.
pub const STRAY_LINE: u8 = 30;

/// The hart went on after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Strayed {
    /// How often the line was found closed, of [`OPENED`] times that it was opened.
    pub closed: u32,
    /// The first line of the hart that is marked as raised without a row; none where none is.
    pub line: Option<u8>,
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

/// The program ends by a crash of this kind, once the answer is out.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Crash {
    /// Hart 1 executes an illegal instruction, and hart 0 panics so many microseconds before
    /// that instant, or behind it where the number is negative: at most [`MOST_APART_MICROS`] either way. Which of the
    /// two comes to its record sooner is the image's layout's to say.
    PanicBesideATrap { ahead_micros: i32 },
    /// Hart 0 executes an illegal instruction while hart 1 does as `peer` says.
    TrapBeside { peer: Peer, stop: Stop },
    /// A hart executes an illegal instruction in a handler of the doors' level, entered from the
    /// handler of the line below.
    TrapInNestedInterrupts { hart: Which, then: Then },
}

/// What hart 1 does as hart 0 traps.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Peer {
    Computes,
    /// It waits for an interrupt, as its executor does.
    Rests,
}

/// What the program's own platform answers the fatal path that would stop the other hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stop {
    /// As the chip's does.
    Taken,
    /// The core-control words are another's.
    Refused,
}

/// What follows the first exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Then {
    /// Its handler ends the program.
    Ends,
    /// A second one inside its handler, which locks the hart.
    TrapsAgain,
}

/// The most of [`Crash::PanicBesideATrap`].
pub const MOST_APART_MICROS: i32 = 500;
/// The probe's file that the panic of [`Crash::PanicBesideATrap`] is in.
pub const PANICS_IN: &str = "hart-1/src/harts.rs";
/// The functions of the probe that a trap in nested interrupts is told to have been in, from the
/// inner to the outer.
pub const NESTED_IN: [&str; 2] = ["trap_in_the_upper", "ring_from_the_lower"];
/// The level of the lower of the two handlers. `mcause` has it at the trap: an exception leaves there
/// the level that the last interrupt's entry interrupted.
/// SOURCE: `HW_S31_EXCEPTION_KEEPS_MPIL_20261229`.
pub const LOWER_LEVEL: u8 = 0x1f;

/// It is told to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Crashing;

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

/// Hart 0 copies a text of [`TEXT`] octets, sums it, or both, by `form`, [`GOES`] times.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Text {
    pub form: Form,
    pub from: Side,
    pub to: Side,
    pub lines: TextLines,
    pub code: Code,
}

/// How a text is gone through.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Form {
    /// Not at all: what the look at the counters costs.
    Nothing,
    /// The network's own, `Checksum::copied`.
    Product,
    /// The compiler's copy, and no sum.
    Memcpy,
    /// The same, and a sum over the copy by halves.
    HalvesBehind,
    /// Four words a step, a length asked for on each side, and four sums.
    Fours,
    /// Four words a step by one length for both sides, and one sum.
    FoursOneSum,
    Eights,
    Sixteens,
    /// Eight words a step, and a sum of 64 bits.
    EightsWide,
    /// Eight words a step copied, and no sum.
    Copies,
    /// Eight words a step summed, and no copy.
    Sums,
}

/// One end of a text: its memory, and how many octets it begins behind a word.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Side {
    pub lies: TextLies,
    pub off: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TextLies {
    /// Past the data cache.
    Sram,
    /// Behind it.
    Psram,
}

/// What of the texts the data cache holds as a go begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TextLines {
    Held,
    ThrownOut,
}

/// Where the loop lies, and what of it the instruction cache holds as a go begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Code {
    /// Behind the cache, which holds it.
    Psram,
    /// Behind the cache, thrown out of it.
    PsramCold,
    Sram,
}

/// The octets of a text: a datagram's of a whole packet of 1 500.
pub const TEXT: u32 = 1_472;
pub const GOES: u32 = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TextRan {
    Ran(Texts),
    /// The form does not lie there, a side begins past a word, or the cache's engine did not end.
    Refused,
}

/// What the goes took, the counters' own cost ([`Form::Nothing`]) among it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Texts {
    pub least_cycles: u32,
    pub median_cycles: u32,
    pub longest_cycles: u32,
    /// Of the shortest go.
    pub instructions: u32,
    /// The goes whose copy or sum was not the text's.
    pub wrong: u32,
}

/// The reason of the program that ends since hart 1 did not answer in time.
pub const SILENT: &str = "hart-1-silent";
/// The reason of the program that ends since a run did not end in time.
pub const STUCK: &str = "wakes-stuck";

oer_protocols_host_link_device::service! {
    /// The requests of the hart-1 service.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Cross(Cross) => command cross,
        Window(Window) => command window,
        Ring(Ring) => command ring,
        RingBoth(RingBoth) => command ring_both,
        Hold(Hold) => command hold,
        Level(Level) => command level,
        Miss(Miss) => command miss,
        Clock(Clock) => command clock,
        Walk(Walk) => command walk,
        Copy(Copy) => command copy,
        Upkeep(Upkeep) => command upkeep,
        Text(Text) => command text,
        Whole(Whole) => command whole,
        Wait(Wait) => command wait,
        Runs(Runs) => command runs,
        Looks(Looks) => command looks,
        Stray(Stray) => command stray,
        TrapBoth(TrapBoth) => command trap,
        Lock(Lock) => command lock,
        Crash(Crash) => command crash,
        Hang(Hang) => command hang,
    }
}
