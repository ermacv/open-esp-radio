//! The bootstrap's lines, each one record of the early writer.
//!
//! The writer waits for room in the console's FIFO once a record. Nobody may read it: on a
//! charger, or with no program at the port, every record waits its whole time. So a line is
//! put together here and handed over at once, and the chip's profile counts the lines of a
//! start ([`Line::ALL`]) against the boot's budget where it compiles.

#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_platform::EarlyText;

/// A line that a start prints on its way to the runtime, each at most once. A failure's line is
/// none of them: it ends the start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Line {
    /// The stage the last start reached, and this one's number.
    Start,
    /// Where each hart stood.
    Stood,
    SlowClock,
    Brownout,
    Caches,
    Flash,
    CpuClock,
    /// Whether the voltage monitor's loop drives the harts' regulator, and what it came to.
    CoreVoltage,
    Init,
    PsramSupply,
    Psram,
    SourceCrc,
    DestinationCrc,
    FlashTiming,
    FlashTuned,
    Handoff,
}

impl Line {
    /// Every line of a start.
    pub const ALL: [Self; 16] = [
        Self::Start,
        Self::Stood,
        Self::SlowClock,
        Self::Brownout,
        Self::Caches,
        Self::Flash,
        Self::CpuClock,
        Self::CoreVoltage,
        Self::Init,
        Self::PsramSupply,
        Self::Psram,
        Self::SourceCrc,
        Self::DestinationCrc,
        Self::FlashTiming,
        Self::FlashTuned,
        Self::Handoff,
    ];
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
pub(crate) fn say<C: EarlyText>(_line: Line, write: impl FnOnce(&mut Text)) {
    record::<C>(write);
}

/// Print a line that ends the start, which `write` puts together.
#[cfg(target_arch = "riscv32")]
pub(crate) fn record<C: EarlyText>(write: impl FnOnce(&mut Text)) {
    let mut text = Text::new();
    write(&mut text);
    // Best effort: the writer counts what found no room.
    C::text(text.octets());
}
