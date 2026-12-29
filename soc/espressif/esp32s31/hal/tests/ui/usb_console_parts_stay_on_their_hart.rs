#![no_std]
use oer_soc_espressif_esp32s31_hal::{
    peripherals::usb_serial_jtag::UsbConsole, system::boot::EarlyConsole,
};

fn other_hart<T: Send>(_: T) {}

// At the device the registers' place crosses a hart; the writer and the driver's block do not.
pub fn keep(early: EarlyConsole, console: UsbConsole) {
    other_hart(());
    let _ = (&early, &console);
    #[cfg(ui_reject)]
    other_hart(early); // ui-error: E0277
    #[cfg(ui_reject)]
    other_hart(console); // ui-error: E0277
}
