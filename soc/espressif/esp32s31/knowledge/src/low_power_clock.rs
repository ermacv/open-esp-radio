//! Bluetooth's low-power clock.

use oer_portable_values_bounded::bits::U32;

/// The code of Bluetooth's low-power divider over the main crystal, in the twelve bits of
/// `MODEM_LPCON.LP_TIMER_CONF`: 40 MHz / (399 + 1) = 100 kHz.
///
/// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK.
pub const BLUETOOTH_MAIN_XTAL_LOW_POWER_DIVIDER: U32<12> = U32::constant::<399>();
