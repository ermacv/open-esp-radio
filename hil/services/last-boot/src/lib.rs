#![no_std]
#![forbid(unsafe_code)]
//! The HIL last-boot service: the running program ends in the way the host asks, once
//! its answer is out, or says it is well. What the next start is told of it answers the
//! base module (`base/boot`).

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_hil_protocol::messages! {
    endpoint End = "last-boot/end" => Ending;
    endpoint SayWell = "last-boot/well" => Well;
    endpoint AskStart = "last-boot/start" => Started;
    endpoint TryReset = "last-boot/try-console-reset" => Trying;
    endpoint AskTimes = "last-boot/console-times" => Times;
    endpoint AskWords = "last-boot/console-words" => Words;
    topic Trying = "last-boot/trying-console-reset";
    topic Times = "last-boot/console-times-seen";
    topic Words = "last-boot/console-words-seen";
    topic Ending = "last-boot/ending";
    topic Well = "last-boot/said-well";
    topic Started = "last-boot/started";
}

/// End the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct End(pub Way);

/// How the program ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    /// It restarts, and so many starts after it refuse one after the other, by the name
    /// [`REFUSED`].
    RefusedStarts(u16),
    /// By a CPU exception: an instruction that is none.
    Trapped,
    /// By a CPU exception as [`Way::Trapped`], and while it is handled by the load of
    /// [`Way::Unmapped`] from the PSRAM's window.
    TrappedTwice,
    /// By a CPU exception inside an interrupt's handler.
    TrappedInAnInterrupt,
    /// It keeps its hart, so that nothing feeds the watchdog.
    Starved,
    /// By a fault of its own, [`FAULT`].
    Fault,
    /// It restarts the chip.
    Restart,
    /// After a load from a page that nothing maps, in this window: by the fault
    /// [`LOAD_ANSWERED`] if the load gives a word, else as the load ends it.
    Unmapped(Window),
}

/// A window of the cached memory outside the chip.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Window {
    /// The flash's, past the image: a hart may read all of this window.
    Flash,
    /// The PSRAM's, past the memory the part holds, where a hart has no access.
    Psram,
}

/// Where in its page the load of [`Way::Unmapped`] is: the lowest twelve bits of the
/// address, by which a trap's `mtval` is known to be this load's.
pub const LOADED_AT: u32 = 0x5a8;

/// The reason of the start that refuses.
pub const REFUSED: &str = "asked-to-refuse";
/// The reason of the program that ends by a fault.
pub const FAULT: &str = "asked-to-fault";
/// The reason of the program whose load from an unmapped page answered.
pub const LOAD_ANSWERED: &str = "unmapped-load-answered";

/// The program ends once this answer had its time to leave.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Ending;

/// Ask how this start began.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskStart;

/// The most starts whose cause is kept of a row that refuses.
pub const CAUSES: usize = 12;

/// How it did.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Started {
    /// The time from the bootstrap's first step, which sets the counter to zero, to the program.
    pub after_micros: u32,
    /// Hart 0's reset cause as each start read it since the program was last asked to refuse,
    /// the first refusal's first and this one's last, as many as are kept; zero after them.
    pub causes: [u8; CAUSES],
}

/// Do this to the console's block once the answer is out.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TryReset(pub Variant);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Variant {
    /// Nothing is written: what comes is the program's own way back.
    Nothing,
    /// The block's reset set and cleared.
    Pulse,
    /// The leave for so long, then the pulse.
    LeaveAndPulse { micros: u32 },
    /// The leave for so long, then the pad as it was, without a pulse.
    LeaveAndReturn { micros: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Trying;

/// What came of the last try. Its arrival tells the program that the host is there.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskTimes;

/// Microseconds from the end of the last write, none for what was not seen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Times {
    /// The first start of a frame.
    pub frame: Option<u32>,
    /// The bus first read in its reset, and first read out of it after that.
    pub bus_in_reset: Option<u32>,
    pub bus_stands: Option<u32>,
    /// The program made its own way back, for want of a host.
    pub own_way_back: Option<u32>,
    pub asked: Option<u32>,
}

/// The block's words at a moment ([`MOMENTS`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskWords(pub u8);

/// The moments that words are kept of.
pub const MOMENTS: [&str; 8] = [
    "received", "before", "held", "released", "1ms", "10ms", "100ms", "1000ms",
];
/// The block's words from `EP1_CONF` on: `EP1` before it is the FIFO, whose read takes an octet.
pub const BLOCK_WORDS: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Words {
    pub taken: bool,
    pub block: [u32; BLOCK_WORDS],
    /// `USB_DEVICE_CTRL0` and `SYS_HP_USB_DEVICE_CTRL`.
    pub clocks: [u32; 2],
}

impl Words {
    pub const NONE: Self = Self {
        taken: false,
        block: [0; BLOCK_WORDS],
        clocks: [0; 2],
    };
}

/// Say that this start is well.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SayWell;

/// It is said: the next start is the first of a new row.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Well;

oer_protocols_hil_agent::service! {
    /// The requests of the last-boot service.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        End(End) => command end,
        SayWell(SayWell) => command say_well,
        AskStart(AskStart) => command ask_start,
        TryReset(TryReset) => command try_reset,
        AskTimes(AskTimes) => command ask_times,
        AskWords(AskWords) => command ask_words,
    }
}
