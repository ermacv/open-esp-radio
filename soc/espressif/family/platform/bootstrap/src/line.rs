//! The bootstrap's lines, each one record of the early writer.
//!
//! The writer waits for room in the console's FIFO once a record. Nobody may read it: on a
//! charger, or with no program at the port, every record waits its whole time. So a line is
//! put together here and handed over at once, and the chip's profile counts the lines of a
//! start ([`Line::ALL`]) against the boot's budget where it compiles.

#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_platform::EarlyText;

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
    Psram,
    SourceCrc,
    DestinationCrc,
    FlashTiming,
    FlashTuned,
    Handoff,
}

impl Line {
    /// How many lines come before this one at the most.
    pub const fn before(self) -> usize {
        self as usize
    }
}

#[cfg(any(test, target_arch = "riscv32"))]
/// The octets of the longest line, a PMA write's failure, and room beside it.
const LONGEST: usize = 128;

#[cfg(any(test, target_arch = "riscv32"))]
/// A line put together. What no line has, an octet past the longest, is left out.
pub(crate) struct Text {
    octets: [u8; LONGEST],
    length: usize,
}

#[cfg(any(test, target_arch = "riscv32"))]
impl Text {
    pub(crate) const fn new() -> Self {
        Self {
            octets: [0; LONGEST],
            length: 0,
        }
    }

    pub(crate) fn push(&mut self, more: &[u8]) {
        let place = self.octets.iter_mut().skip(self.length);
        self.length = self.length.saturating_add(
            place
                .zip(more)
                .map(|(place, octet)| *place = *octet)
                .count(),
        );
    }

    pub(crate) fn octets(&self) -> &[u8] {
        self.octets.get(..self.length).unwrap_or(&[])
    }
}

/// Print `line`, which `write` puts together.
#[cfg(target_arch = "riscv32")]
pub(crate) fn say(console: &mut impl EarlyText, _line: Line, write: impl FnOnce(&mut Text)) {
    record(console, write);
}

/// Print a line that ends the start, which `write` puts together.
#[cfg(target_arch = "riscv32")]
pub(crate) fn record(console: &mut impl EarlyText, write: impl FnOnce(&mut Text)) {
    let mut text = Text::new();
    write(&mut text);
    // Best effort: the writer counts what found no room, and tells it.
    let _counted = console.text(text.octets());
}
