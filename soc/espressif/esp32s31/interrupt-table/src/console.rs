//! The USB Serial/JTAG console over the table's entry.

use oer_soc_espressif_esp32s31_composition::console::{Binding, ConsoleClock, Device};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::boot::EarlyConsole;
use oer_soc_espressif_family_interrupt_table::Leaves;

use crate::{ConsoleToken, InterruptTable, WakeToken};

oer_soc_espressif_family_platform_runtime::placed_static! {
    static BINDING: Binding = Binding::new::<ConsoleToken, WakeToken>(), in critical_data "console_usb";
}

/// The console's interrupt raises its endpoint's signal.
pub(crate) fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    BINDING.interrupt(part)
}

/// The console's device, over this table's entry.
pub type ConsoleDevice = Device<ConsoleToken>;

/// The console over the block that the early writer has until now, its interrupt bound on
/// hart 0: [`Device::on`] switches it on. `early` ends here, so no line is written by it any
/// more, and `oer::println!` needs another console.
pub fn device(
    hart: &Hart0<InterruptTable>,
    early: EarlyConsole,
    token: ConsoleToken,
    clock: ConsoleClock,
) -> Device<ConsoleToken> {
    BINDING.device(hart.router(), early, token, clock)
}
