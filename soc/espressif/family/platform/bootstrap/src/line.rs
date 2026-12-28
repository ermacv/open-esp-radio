//! The bootstrap's lines, each one record of the early writer: a line of the host link by the
//! lane 0, whose text is in the bootstrap's ELF.
//!
//! The writer waits for room in the console's FIFO once a record. Nobody may read it: on a
//! charger, or with no program at the port, every record waits its whole time. So the chip's
//! profile counts the lines of a start ([`Line::ALL`]) against the boot's budget where it compiles.
//! The frames that name the bootstrap's texts go within the wait of the line behind them.

#[cfg(any(test, target_arch = "riscv32"))]
use oer_portable_time_contracts_clock::Clock;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_portable_time_values::DomainDuration;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_protocols_host_link_line::EarlyLine;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_protocols_host_link_wire::{Before, Stage, Stamp, Table, Turn};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_boot::wait::{Boot, BootInstant};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_contracts_platform::{EarlyFrames, EarlyLog, Written};

/// The lines and their list, which is so whole by its making.
macro_rules! lines {
    ($($(#[$doc:meta])* $line:ident,)*) => {
        /// A line that a start prints on its way to the runtime, each at most once and in this
        /// order. A failure's line is none of them: it ends the start.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Line {
            $($(#[$doc])* $line,)*
        }

        impl Line {
            /// Every line of a start.
            pub const ALL: &'static [Self] = &[$(Self::$line,)*];
        }
    };
}

lines! {
    /// The stage the last start reached, and this one's number.
    Start,
    /// Why the last start refused, if it did.
    Refused,
    /// Where the boot hart stood.
    Stood,
    /// Whether the console was found as wanted, or set up.
    Console,
    SlowClock,
    /// Where the bias reference's code comes from, and which it is.
    BiasReference,
    Brownout,
    Caches,
    Flash,
    /// The first at the boot's own CPU clock.
    CpuClock,
    /// Whether the voltage monitor's loop drives the harts' regulator, and what it came to.
    CoreVoltage,
    Init,
    PsramSupply,
    /// Where the PSRAM is read, between which ends, and how warm the die is.
    PsramWindow,
    FlashTiming,
    FlashTuned,
    Psram,
    DestinationCrc,
    Handoff,
}

impl Line {
    /// How many lines come before this one at the most.
    pub const fn before(self) -> usize {
        self as usize
    }
}

/// How long after it was said the line that ends the start is said again. Nothing else runs by
/// then, and the watchdog, which nobody feeds, ends it: some nine lines at the most.
#[cfg(any(test, target_arch = "riscv32"))]
pub const LAST_LINE_EVERY: DomainDuration<Boot> = DomainDuration::from_secs(1);

/// What is left to do of the line that ends the start.
#[cfg(any(test, target_arch = "riscv32"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LastLine {
    /// Its time to be said again has come.
    Again,
    /// Nothing: it went out, and without a clock nobody knows when a second is over.
    Said,
}

/// The bootstrap's console: the early writer with the boot's clock and the name of the
/// bootstrap's texts.
#[cfg(any(test, target_arch = "riscv32"))]
pub struct Console<'c, E, C> {
    early: E,
    /// None where the counter's latch did not settle: the start ends on that, and its lines have
    /// the time zero.
    clock: Option<&'c C>,
    texts: Table,
}

#[cfg(any(test, target_arch = "riscv32"))]
impl<'c, E: EarlyFrames, C: Clock<Boot>> Console<'c, E, C> {
    pub const fn new(early: E, clock: Option<&'c C>, texts: Table) -> Self {
        Self {
            early,
            clock,
            texts,
        }
    }

    const fn who(&self) -> Stage {
        Stage::Bootstrap {
            turn: Turn::First,
            table: self.texts,
        }
    }

    fn now(&self) -> Option<BootInstant> {
        self.clock.map(Clock::now)
    }
}

/// A line's time.
#[cfg(any(test, target_arch = "riscv32"))]
fn stamp(said: Option<BootInstant>) -> Stamp {
    let counted = said.and_then(|said| said.checked_duration_since(BootInstant::EPOCH));
    Stamp::of_micros(counted.map_or(0, |counted| counted.as_micros()))
}

#[cfg(any(test, target_arch = "riscv32"))]
impl<E: EarlyFrames, C: Clock<Boot>> EarlyLog for Console<'_, E, C> {
    fn line(&mut self, line: &EarlyLine) -> Written {
        let (who, at) = (self.who(), stamp(self.now()));
        self.early.line(who, at, line)
    }
}

/// The console as each step of the start is lent it.
#[cfg(any(test, target_arch = "riscv32"))]
pub trait BootLog: EarlyLog {
    /// Say the line that ends the start, behind the name of the texts, and wait until it is
    /// to be said again: it is what a person reads of a board that stays dark, who may open the
    /// console after it was said.
    fn last(&mut self, line: &EarlyLine) -> LastLine;
    /// The name of the texts, and what the program goes on from.
    fn left(&self) -> (Table, Before);
}

#[cfg(any(test, target_arch = "riscv32"))]
impl<E: EarlyFrames, C: Clock<Boot>> BootLog for Console<'_, E, C> {
    fn last(&mut self, line: &EarlyLine) -> LastLine {
        let (who, said) = (self.who(), self.now());
        let written = self.early.last(who, stamp(said), line);
        match (self.clock.zip(said), written) {
            (Some((clock, said)), _) => {
                let again = said.saturating_add(LAST_LINE_EVERY);
                while clock.now() < again {}
                LastLine::Again
            }
            (None, Written::Cut) => LastLine::Again,
            (None, Written::Whole) => LastLine::Said,
        }
    }

    fn left(&self) -> (Table, Before) {
        (self.texts, self.early.before())
    }
}

/// Say `line`, which stands at `_place` of the start.
#[cfg(any(test, target_arch = "riscv32"))]
pub(crate) fn say(console: &mut impl BootLog, _place: Line, line: &EarlyLine) {
    // Best effort: the writer counts what found no room, and the next line tells it.
    let _counted = console.line(line);
}

#[cfg(test)]
mod tests;
