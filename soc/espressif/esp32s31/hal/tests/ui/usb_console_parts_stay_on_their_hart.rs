#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::{UsbEndpoint, UsbPads};

fn other_hart<T: Send>(_: T) {}

// At the device the registers' place crosses a hart; the parts do not.
pub fn keep(endpoint: UsbEndpoint, pads: UsbPads) {
    other_hart(());
    let _ = (&endpoint, &pads);
    #[cfg(ui_reject)]
    other_hart(endpoint); // ui-error: E0277
    #[cfg(ui_reject)]
    other_hart(pads); // ui-error: E0277
}
