//! The console over the entry of this image's own table.

use oer_soc_espressif_esp32s31_composition::console::{Binding, ConsoleClock, Device};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::boot::EarlyConsole;
use oer_soc_espressif_family_interrupt_table::Leaves;

use crate::image::{ConsoleUsb, InterruptTable, WakeToken};

oer_soc_espressif_family_platform_runtime::placed_static! {
    static BINDING: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's interrupt raises its endpoint's signal.
pub(crate) fn interrupt(part: &mut ConsoleInterrupt) -> Leaves {
    BINDING.interrupt(part)
}

/// The console on hart 0.
pub(crate) fn device(
    hart: &Hart0<InterruptTable>,
    early: EarlyConsole,
    token: ConsoleUsb,
    clock: ConsoleClock,
) -> Device<ConsoleUsb> {
    BINDING.device(hart.router(), early, token, clock)
}
