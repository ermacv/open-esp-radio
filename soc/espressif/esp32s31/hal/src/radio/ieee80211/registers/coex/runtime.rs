//! Closed runtime Wi-Fi COEX/PTI register leaves.

use super::super::WifiPowerWords;
use oer_ip_espressif_wifi_mac_block::Pti;
use oer_portable_machine_mmio::Placement;
use oer_portable_time_values::Duration;

/// A span of the beacon's reception, as the vendor's operation takes it: sixteen bits of
/// microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxBeaconSpan(u16);

impl RxBeaconSpan {
    /// `span`, or none where it is longer than sixteen bits hold.
    pub const fn new(span: Duration) -> Option<Self> {
        match span.as_micros().to_le_bytes() {
            [low, high, 0, 0, 0, 0, 0, 0] => Some(Self(u16::from_le_bytes([low, high]))),
            _ => None,
        }
    }
}

impl<P: Placement> WifiPowerWords<P> {
    /// Publish the receive beacon's two priorities in the vendor's order. A wake
    /// time's lies beside the second one and has no operation until its first
    /// user.
    ///
    /// SOURCE: complete pinned
    /// `libpp.a[hal_coex.o]::hal_set_rx_beacon_pti`.
    pub fn set_rx_beacon_pti(&mut self, first: Pti, second: Pti) {
        let runtime = &mut self.coex_runtime;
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
    pub fn set_rx_beacon_time(&mut self, window: RxBeaconSpan, time: RxBeaconSpan) {
        self.rtc_timer_update.modify_rx_beacon_time_low(|w| {
            w.set_value(window.0);
        });
        let [_, time_high] = time.0.to_le_bytes();
        self.coex_runtime.modify_rx_beacon_time_high(|w| {
            w.set_value(time_high);
        });
    }

    /// Take the receive beacon's priorities back.
    ///
    /// SOURCE: complete pinned
    /// `libpp.a[hal_coex.o]::hal_clear_rx_beacon_pti`.
    pub fn clear_rx_beacon_pti(&mut self) {
        self.coex_runtime.modify_clear_request(|w| {
            w.set_rx_beacon();
        });
    }
}

#[cfg(test)]
mod tests;
