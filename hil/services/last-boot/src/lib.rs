#![no_std]
#![forbid(unsafe_code)]
//! The HIL last-boot service: the running program ends in the way the host asks, once
//! its answer is out, or says it is well. What the next start is told of it answers the
//! base module (`base/boot`).

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint End = "last-boot/end" => Ending;
    endpoint SayWell = "last-boot/well" => Well;
    endpoint AskStart = "last-boot/start" => Started;
    endpoint LeaveUsb = "last-boot/leave-usb" => Leaving;
    endpoint AskConsole = "last-boot/console" => Console;
    endpoint AskBrownout = "last-boot/brownout" => Brownout;
    endpoint AskStands = "last-boot/stands" => Stands;
    topic Ending = "last-boot/ending";
    topic Well = "last-boot/said-well";
    topic Started = "last-boot/started";
    topic Leaving = "last-boot/leaving-usb";
    topic Console = "last-boot/console-is";
    topic Brownout = "last-boot/brownout-is";
    topic Stands = "last-boot/stands-so";
}

/// End the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct End(pub Way);

/// A step on the power glitch's detector.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Move {
    AsTheLoader,
    Resets(u8),
    Byte(u8, u8),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskStands;
/// The words and bytes of the detector.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stands {
    pub side: u32,
    pub resets: u32,
    pub forced: u32,
    pub range: u16,
    pub control: u16,
    pub low: u16,
    pub high: u16,
}

/// How the program ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Way {
    /// It goes on, unless the detector ends it.
    Detector(Move),
    /// It restarts, and so many starts after it refuse one after the other, by the name
    /// [`REFUSED`].
    RefusedStarts(u16),
    /// It restarts, and the program of the next start ends at its first line in this way.
    AtTheFirstLine(Failure),
    /// By a CPU exception: an instruction that is none.
    Trapped,
    /// By a CPU exception as [`Way::Trapped`], and while it is handled by the load of
    /// [`Way::Unmapped`] from the PSRAM's window.
    TrappedTwice,
    /// By a CPU exception inside an interrupt's handler.
    TrappedInAnInterrupt,
    /// By its task's stack, which it goes down by calls until it stores into the guard below it.
    OverStack,
    /// It keeps its hart, so that nothing feeds the watchdog.
    Starved,
    /// By a fault of its own, [`FAULT`].
    Fault,
    /// It restarts the chip.
    Restart,
    /// It takes its console off USB, closes the console's clocks, and restarts the chip so.
    RestartWithoutConsole,
    /// After a load from where nothing lies, in this window: by the fault
    /// [`LOAD_ANSWERED`] if the load gives a word, else as the load ends it.
    Unmapped(Window),
}

/// How a program fails at its first line, before it took its chip over.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Failure {
    /// By a panic with the message [`PANICKED`].
    Panic,
    /// By a CPU exception: an instruction that is none.
    Exception,
}

/// Where nothing answers a load.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Window {
    /// The flash's, past the image: a hart may read all of this window.
    Flash,
    /// The PSRAM's, past the memory the part holds, where a hart has no access.
    Psram,
    /// An address of the peripherals' space without a device: the bus refuses the load.
    Peripherals,
}

/// Where in its page the load of [`Way::Unmapped`] is: the lowest twelve bits of the
/// address, by which a trap's `mtval` is known to be this load's.
pub const LOADED_AT: u32 = 0x5a8;
/// The bytes of the page that it counts in.
pub const PAGE: u32 = 1 << 12;

/// Whether `address` is that load's, in whichever window.
pub const fn is_the_load(address: u32) -> bool {
    address % PAGE == LOADED_AT
}

/// The reason of the start that refuses.
pub const REFUSED: &str = "asked-to-refuse";
/// What the program says that panics, which its `panic!` repeats: only a literal is kept.
pub const PANICKED: &str = "asked to panic";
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

/// Say that this start is well.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SayWell;

/// It is said: the next start is the first of a new row.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Well;

/// Take the console off USB, and put it back at once: the program goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LeaveUsb;

/// The console leaves once this answer had its time to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Leaving;

/// Ask how the program found its console as it switched it on last.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskConsole;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Console {
    /// How many times this program switched it on.
    pub on: u32,
    pub found: Found,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Found {
    /// Every compared word as wanted: nothing was written.
    AsWanted,
    /// It was set up, its reset among the steps.
    SetUp,
}

/// Ask what the program did with the brownout detector as it started: it read it, switched it off
/// and on again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskBrownout;

/// What the detector's control words were, read back each time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Brownout {
    /// As the start left the program.
    pub started: Detector,
    /// Behind the switch-off.
    pub off: Detector,
    /// Switched on again.
    pub on: Detector,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Detector {
    /// Armed, with every word as the bootstrap writes it.
    On,
    /// Its event is disarmed, and nothing of the chip is acted on.
    Off,
    Neither,
}

oer_protocols_host_link_device::service! {
    /// The requests of the last-boot service.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        End(End) => command end,
        SayWell(SayWell) => command say_well,
        AskStart(AskStart) => command ask_start,
        LeaveUsb(LeaveUsb) => command leave_usb,
        AskConsole(AskConsole) => command ask_console,
        AskBrownout(AskBrownout) => command ask_brownout,
        AskStands(AskStands) => command ask_stands,
    }
}
