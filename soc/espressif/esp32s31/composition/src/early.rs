//! The lines that a program says before its console's device exists, by the lane 0.

use oer_ip_espressif_systimer_access_order::{CounterLatch as _, count};
use oer_protocols_host_link_device::lanes::stamp;
use oer_protocols_host_link_line::{EarlyLine, Line};
use oer_protocols_host_link_wire::{Before, CrashStack, Level, Stage, Stamp, Table, Turn};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::system_timer::SystimerCounter,
    system::{
        boot::EarlyConsole,
        root::{ConsoleAtStart, Hardware},
    },
};
use oer_soc_espressif_family_contracts_layout::texts;
use oer_soc_espressif_family_contracts_platform::{EarlyFrames as _, EarlyLog, EndLog, Written};
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks;
use oer_soc_espressif_family_platform_runtime::starts;

use crate::start::SystemClock;

/// The low octet of the number of this start, which each of its frames carries. Without a number
/// of its own a start is told by its boot's identity alone.
pub(crate) fn start() -> u8 {
    starts::this().map_or(0, |start| start.get().to_le_bytes()[0])
}

/// Where this program's writer goes on from: the bootstrap's hand-over, or the start's beginning
/// where that left nothing.
pub(crate) fn speaks() -> Speaks {
    let before = starts::spoken().map_or(Before::NONE, |spoken| Before {
        next: spoken.next,
        lost: spoken.lost.into(),
    });
    Speaks::behind(start(), before)
}

/// Who speaks: this program, by the name of its texts and of its bootstrap's.
fn program() -> Stage {
    Stage::Program {
        turn: Turn::First,
        table: Table(texts::name()),
        bootstrap: starts::spoken().map(|spoken| Table(spoken.table)),
    }
}

/// The early writer while the ground is taken over: the lines have the time of the system timer's
/// counter, which runs since the bootstrap.
pub struct Booting<'h> {
    console: &'h mut EarlyConsole,
    counter: &'h SystimerCounter,
}

impl<'h> Booting<'h> {
    pub(crate) const fn of(hardware: &'h mut Hardware) -> Self {
        Self {
            console: &mut hardware.console.early,
            counter: &hardware.system_timer.timer.counter,
        }
    }

    fn now(&self) -> Stamp {
        Stamp::of_micros(
            SystimerCounter::RATE
                .counted(count(self.counter))
                .as_micros(),
        )
    }
}

impl EarlyLog for Booting<'_> {
    fn line(&mut self, line: &EarlyLine) -> Written {
        let at = self.now();
        self.console.line(program(), at, line)
    }
}

impl EndLog for Booting<'_> {
    fn crash_stack(&mut self, stack: &CrashStack<'_>) -> Written {
        self.console.crash_stack(program(), stack)
    }
}

/// The early writer as a program's own lines go by it, before the console's device is made of
/// it: `log!(early(&mut chip.console, &time.clock), Info, "up after {} us", took)`. It lets
/// every level through, and answers whether the line went out whole ([`Written`]).
pub const fn early<'h>(console: &'h mut ConsoleAtStart, clock: &'h SystemClock) -> EarlyLane<'h> {
    EarlyLane {
        console: &mut console.early,
        clock,
    }
}

/// What [`early`] gives.
pub struct EarlyLane<'h> {
    console: &'h mut EarlyConsole,
    clock: &'h SystemClock,
}

impl EarlyLane<'_> {
    /// Say the line that `make` makes.
    pub fn say(&mut self, _: Level, make: impl FnOnce() -> Line) -> Written {
        let at = stamp(self.clock);
        self.console.line(program(), at, &make().early())
    }
}
