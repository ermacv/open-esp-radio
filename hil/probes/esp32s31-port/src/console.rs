//! The console over the entry of this image's own table.

use oer_soc_espressif_esp32s31_composition::console::{self, ConsoleClock, Device};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::system::root::ConsoleAtStart;

use crate::image::{ConsoleUsb, InterruptTable};

/// The console on hart 0.
pub(crate) fn device(
    hart: &Hart0<InterruptTable>,
    start: ConsoleAtStart,
    token: ConsoleUsb,
    clock: ConsoleClock,
) -> Device<ConsoleUsb> {
    console::device(hart.router(), start, token, clock)
}
