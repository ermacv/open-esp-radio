//! The USB Serial/JTAG console over the table's entry.

use oer_soc_espressif_esp32s31_composition::console::{Binding, Console, NotOpened, Pads};
use oer_soc_espressif_esp32s31_composition::start::Hart0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_family_interrupt_table::Leaves;

use crate::{ConsoleToken, InterruptTable, WakeToken};

oer_soc_espressif_family_platform_runtime::placed_static! {
    static BINDING: Binding = Binding::new::<ConsoleToken, WakeToken>(), in critical_data "console_usb";
}

/// The console's interrupt raises its endpoint's signal.
pub(crate) fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    BINDING.interrupt(part)
}

/// Open the console over the block the early writer used until now, its interrupt
/// bound on hart 0. From here on the early writer writes nothing (`oer::println!`
/// answers `false`), and a fatal note finds the block held: the next boot says it.
/// The pads are the caller's to hold.
///
/// # Errors
/// [`NotOpened`], with the token: the early writer kept the block.
pub fn open(
    hart: &Hart0<InterruptTable>,
    token: ConsoleToken,
) -> Result<(Console, Pads), NotOpened<ConsoleToken>> {
    BINDING.open(&hart.on_hart(), hart.router(), token)
}
