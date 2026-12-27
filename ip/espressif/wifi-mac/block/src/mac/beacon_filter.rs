//! The hardware's beacon filter of the station.

use oer_portable_machine_mmio::Placement;

use super::Mac;

impl<P: Placement> Mac<P> {
    /// Switch the hardware's beacon filter off, as before a connected station without power save.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac.o]::hal_disable_sta_beacon_filter`
    /// clears CONTROL bits 2:0, then the matching interrupt-enable bit 15.
    /// Both constants of the enable word hold bit 15 clear
    /// ([`Self::open_interrupts`]),
    /// so the source is masked before and after this edge.
    pub fn disable_sta_beacon_filter(&mut self) {
        self.sta_beacon_filter
            .modify_sta_beacon_filter_control(|w| {
                w.clear_beacon_filter_enable()
                    .clear_broadcast_wakeup_enable()
                    .clear_unicast_wakeup_enable();
            });
    }
}

#[cfg(test)]
mod tests;
