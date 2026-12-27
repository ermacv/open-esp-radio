//! Closed runtime Wi-Fi COEX/PTI register leaves.

use super::super::{MacPlacement, WifiRadioRegisters};
use oer_ip_espressif_wifi_mac_block::Open;
use oer_ip_espressif_wifi_mac_block::Pti;

impl<M: MacPlacement, Q> WifiRadioRegisters<M, Open<M::Mac, Q>> {
    /// Publish the receive beacon's two priorities in the vendor's order. A wake
    /// time's lies beside the second one and has no operation until its first
    /// user.
    ///
    /// SOURCE: complete pinned
    /// `libpp.a[hal_coex.o]::hal_set_rx_beacon_pti`.
    pub fn set_rx_beacon_pti(&mut self, first: Pti, second: Pti) {
        let runtime = &mut self.power.coex_runtime;
        runtime.modify_rx_beacon_pti(|w| {
            w.set_pti(first.field());
        });
        runtime.modify_beacon_and_twt_pti(|w| {
            w.set_beacon(second.field());
        });
    }

    /// Set the hardware beacon receive window and time.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_coex.o]::hal_set_rx_beacon_time`
    /// replaces bits 15:0 at `0x2010_d854` with the window, then bits 7:0 at
    /// `0x2010_d8a0` with bits 15:8 of the time.
    pub fn set_rx_beacon_time(&mut self, window_micros: u16, time_micros: u32) {
        self.power.rtc_timer_update.modify_rx_beacon_time_low(|w| {
            w.set_value(window_micros);
        });
        let time_high =
            oer_portable_values_bounded::bits::U8::<8>::field_u32::<8>(time_micros).get();
        self.power.coex_runtime.modify_rx_beacon_time_high(|w| {
            w.set_value(time_high);
        });
    }

    /// Take the receive beacon's priorities back.
    ///
    /// SOURCE: complete pinned
    /// `libpp.a[hal_coex.o]::hal_clear_rx_beacon_pti`.
    pub fn clear_rx_beacon_pti(&mut self) {
        self.power.coex_runtime.modify_clear_request(|w| {
            w.set_rx_beacon();
        });
    }
}

#[cfg(test)]
mod tests;
