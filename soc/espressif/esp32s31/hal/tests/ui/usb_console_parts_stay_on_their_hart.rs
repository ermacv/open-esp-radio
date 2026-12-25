#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::{UsbConsole, UsbEndpoint};

fn other_hart<T: Send>(_: T) {}

// At the device the registers' place crosses a hart; the parts do not.
pub fn keep(endpoint: UsbEndpoint, console: UsbConsole) {
    other_hart(());
    let _ = (&endpoint, &console);
    #[cfg(ui_reject)]
    other_hart(endpoint); // ui-error: E0277
    #[cfg(ui_reject)]
    other_hart(console); // ui-error: E0277
}
