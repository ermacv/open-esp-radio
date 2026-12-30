//! The USB Serial/JTAG console over the table's entry.

use oer_soc_espressif_esp32s31_composition::console::{self, ConsoleClock, Device};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::system::root::ConsoleAtStart;

use crate::{ConsoleToken, InterruptTable};

/// The console's device, over this table's entry.
pub type ConsoleDevice = Device<ConsoleToken>;

/// The console over the block that the early writer has until now, its interrupt bound on
/// hart 0: [`Device::on`] switches it on. The early writer ends here, so no line is written by it any
/// more, and `oer::println!` needs another console.
pub fn device(
    hart: &Hart0<InterruptTable>,
    start: ConsoleAtStart,
    token: ConsoleToken,
    clock: ConsoleClock,
) -> Device<ConsoleToken> {
    console::device(hart.router(), start, token, clock)
}
