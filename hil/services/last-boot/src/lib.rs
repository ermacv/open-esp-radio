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
    endpoint Shut = "last-boot/shut" => Shutting;
    endpoint AskGates = "last-boot/gates" => Gates;
    endpoint AskHarts = "last-boot/harts" => HartsClock;
    endpoint TurnBaseband = "last-boot/baseband" => Turning;
    endpoint ReadBaseband = "last-boot/baseband-read" => Turning;
    endpoint LeaveBasebandOff = "last-boot/baseband-stays-off" => Turning;
    endpoint AskSeen = "last-boot/seen" => Seen;
    endpoint AskBaseband = "last-boot/baseband-record" => BasebandRecord;
    topic Ending = "last-boot/ending";
    topic Well = "last-boot/said-well";
    topic Started = "last-boot/started";
    topic Leaving = "last-boot/leaving-usb";
    topic Console = "last-boot/console-is";
    topic Brownout = "last-boot/brownout-is";
    topic Shutting = "last-boot/shutting";
    topic Gates = "last-boot/gates-are";
    topic HartsClock = "last-boot/harts-clock";
    topic Seen = "last-boot/seen-is";
    topic Turning = "last-boot/turning";
    topic BasebandRecord = "last-boot/baseband-was";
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

/// Shut one gate for [`SHUT_FOR_MS`], and open it again. A program that hears nobody in that time, or
/// as long behind it, stops feeding its watchdog, which resets the chip.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Shut(pub Gate);

/// A gate that a start leaves open.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Gate {
    /// The 160 MHz reference's. The voltage's loop, which runs from it, is stopped before, for
    /// the rest of the program.
    Reference160,
    /// The 240 MHz reference's, by the end of the crypto clocks that run from it. Nobody opens it
    /// behind that.
    Reference240,
    /// The bus monitor's two.
    BusMonitor,
    /// The CPU PLL whole, the harts on the crystal meanwhile. The voltage's loop is stopped before and
    /// started again behind.
    CpuPll,
}

/// How long a gate is shut, in milliseconds: the console leaves the bus and comes back in it.
pub const SHUT_FOR_MS: u32 = 12_000;

/// The gate is shut once this answer had its time to leave.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Shutting;

/// Ask how the gates stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskGates;

/// How a gate stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stands {
    Open,
    Shut,
}

/// Who drives the regulators of the harts and of the LP system.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Drives {
    /// The voltage monitor's loop, on a chip that carries its calibration.
    Loop,
    /// The PMU's register.
    Register,
}

/// The gates as the program read them behind its last write of one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Gates {
    /// The gate that is shut now for the host's sake.
    pub shut: Option<Gate>,
    /// The gate of each reference.
    pub reference_160m: Stands,
    pub reference_240m: Stands,
    /// The bus monitor's clocks, a hart's each.
    pub monitor: [Stands; 2],
    /// Who drives the regulators.
    pub voltage: Drives,
}

/// Ask how the harts' clock stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskHarts;

/// The harts' clock behind the program's last write of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HartsClock {
    /// What the hart counts in a millisecond of the system timer, which runs from the crystal.
    pub cycles_per_ms: u32,
    pub root: Root,
    /// By how much each branch divides, less one: the CPU's, the memory's, the system's, the APB's.
    pub dividers: [u8; 4],
    /// The PLL's feedback and its reference.
    pub pair: [u8; 2],
    /// The PLL's 300 MHz gate, its power in the active state and that of its analog-I2C interface.
    pub pll: [Stands; 3],
    /// What went wrong on the way, if anything did.
    pub trouble: Option<Trouble>,
}

/// What feeds the harts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Root {
    Crystal,
    CpuPll,
    Another,
}

/// Which step of the harts' way did not end as it should.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Trouble {
    /// To the crystal: the PLL is on.
    Down,
    /// Back to the PLL.
    Up,
    /// The start of the voltage's loop: the register drives.
    Voltage,
}

/// Switch the 480 MHz PLL off for [`OFF_FOR_MS`] and bring it back, the console taken off USB before. What
/// runs from the PLL is at rest meanwhile: the voltage's loop, the crypto clocks, both references, and the
/// flash, which stays on the crystal for the rest of the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TurnBaseband;

/// Read the PLL's words into a new record, as [`BasebandRecord::before`], and change nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadBaseband;

/// It is begun; for a turn, the console leaves once this answer had its time to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Turning;

/// MEASURE: take the PLL down as [`TurnBaseband`] and leave it so: the program stops feeding its watchdog.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LeaveBasebandOff;

/// MEASURE: ask what the bootstrap of this start saw.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskSeen;

/// MEASURE: how it found the PLL, and the flash's timing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Seen {
    /// The switches as [`Baseband::switches`], and from the third octet on the microseconds of the bring-up.
    pub pll: Option<u32>,
    /// The timing that the sweep chose, and from the third octet on the cached reads that passed.
    pub flash: Option<u32>,
}

/// How long the PLL is off, in milliseconds.
pub const OFF_FOR_MS: u32 = 3_000;

/// Ask for the record of the last turn, of this start or of one before it: the memory that holds it outlives a
/// reset, and not a cut of the power.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskBaseband;

/// How far a turn came, and what the PLL's words were.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BasebandRecord {
    /// None where the memory holds no record.
    pub reached: Option<Reached>,
    /// Before anything was taken down.
    pub before: Baseband,
    /// While the PLL was off: its switches alone, since the analog bus runs from it.
    pub off: u8,
    /// Behind the way back.
    pub back: Baseband,
    /// From the first tie to the calibration's end, in microseconds; zero for one that did not end.
    pub calibrated_us: u32,
}

/// The last step that a turn ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Reached {
    /// The words before are kept.
    Kept,
    /// The console is off USB, and its clocks closed.
    ConsoleOff,
    /// The flash runs from the crystal.
    FlashOnTheCrystal,
    /// The PLL is off.
    Off,
    /// The PLL is on and calibrated.
    On,
    /// All of it but the flash runs from the PLL again; the console is asked back.
    Back,
    /// The host was heard behind it.
    Heard,
}

/// The words of the PLL.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Baseband {
    /// By [`GATE_480M`] and the others behind it.
    pub switches: u8,
    /// The registers of its analog block at [`ANALOG`]; none where a transaction of the bus did not end.
    pub analog: Option<[u8; ANALOG.len()]>,
}

/// The bits of [`Baseband::switches`]: the 480 MHz gate, the two power bits of the active state, the gate of the
/// 160 MHz reference, and the calibration's end and its stop.
pub const GATE_480M: u8 = 1;
pub const POWER: u8 = 2;
pub const POWER_I2C: u8 = 4;
pub const REFERENCE_160M: u8 = 8;
pub const CALIBRATED: u8 = 16;
pub const CALIBRATION_STOPPED: u8 = 32;

/// The registers of the analog block `BBPLL` that are kept: all that the register model has.
pub const ANALOG: [u8; 10] = [0, 1, 2, 3, 4, 5, 6, 8, 9, 0xa];
/// The one of them that the hardware writes: the calibration's flags and the PLL's lock, bit 7.
pub const ANALOG_FLAGS: u8 = 8;
/// The lock's bit there.
pub const LOCKED: u8 = 1 << 7;

oer_protocols_host_link_device::service! {
    /// The requests of the last-boot service.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        End(End) => command end,
        SayWell(SayWell) => command say_well,
        AskStart(AskStart) => command ask_start,
        LeaveUsb(LeaveUsb) => command leave_usb,
        AskConsole(AskConsole) => command ask_console,
        AskBrownout(AskBrownout) => command ask_brownout,
        Shut(Shut) => command shut,
        AskGates(AskGates) => command ask_gates,
        AskHarts(AskHarts) => command ask_harts,
        TurnBaseband(TurnBaseband) => command turn_baseband,
        ReadBaseband(ReadBaseband) => command read_baseband,
        AskBaseband(AskBaseband) => command ask_baseband,
        LeaveBasebandOff(LeaveBasebandOff) => command leave_baseband_off,
        AskSeen(AskSeen) => command ask_seen,
    }
}
