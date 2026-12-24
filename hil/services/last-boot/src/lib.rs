#![no_std]
#![forbid(unsafe_code)]
//! The HIL last-boot service: the running program ends in the way the host asks, once
//! its answer is out, or says it is well. What the next start is told of it answers the
//! base module (`base/boot`).

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_hil_protocol::messages! {
    endpoint End = "last-boot/end" => Ending;
    endpoint AskSaved = "last-boot/saved" => Saved;
    endpoint SayWell = "last-boot/well" => Well;
    topic Saved = "last-boot/saved-pc";
    topic Ending = "last-boot/ending";
    topic Well = "last-boot/said-well";
}

/// End the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct End(pub Way);

/// How the program ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    /// It restarts, and the start after it refuses by the name [`REFUSED`].
    RefusedStart,
    /// By a CPU exception: an instruction that is none.
    Trapped,
    /// By a CPU exception, and by another while the first is handled.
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

/// Where the ROM found each hart's last program counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskSaved;

/// The two words of `g_saved_pc`, as the program found them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Saved(pub [u32; 32]);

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
        AskSaved(AskSaved) => command ask_saved,
        SayWell(SayWell) => command say_well,
    }
}
