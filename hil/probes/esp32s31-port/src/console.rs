//! The console over the entry of this image's own table.

use oer_soc_espressif_esp32s31_composition::console::{Binding, Console, NotOpened, Pads};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_family_interrupt_table::Leaves;

use crate::image::{ConsoleUsb, InterruptTable, WakeToken};

oer_soc_espressif_family_platform_runtime::placed_static! {
    static BINDING: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's interrupt raises its endpoint's signal.
pub(crate) fn interrupt(part: &mut ConsoleInterrupt) -> Leaves {
    BINDING.interrupt(part)
}

/// Open the console on hart 0. The pads are the caller's to hold.
///
/// # Errors
/// [`NotOpened`]: the early writer kept the block.
pub(crate) fn open(
    hart: &Hart0<InterruptTable>,
    token: ConsoleUsb,
) -> Result<(Console, Pads), NotOpened<ConsoleUsb>> {
    BINDING.open(&hart.on_hart(), hart.router(), token)
}
