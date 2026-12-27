//! The power bank's enable word (`MODEM_PWR`) and the one cause a port opens in it.
//!
//! The bank stays closed: no run opens it, since nobody starts a station's beat yet. The vendor opens
//! it together with the beat, and so does the beat's owner, by [`Masked::publish`](crate::Masked::publish).

use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacPlacement;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacPowerInterruptRegisters;

use crate::BankEnable;

/// The events of the power bank a port opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerEvents {
    /// The station's TBTT. The beat itself is a connected station's.
    StationTbtt,
}

impl<M: MacPlacement> BankEnable for MacPowerInterruptRegisters<M> {
    type Mask = PowerEvents;

    /// What an earlier run latched is cleared first, by one sample of it.
    fn publish(&mut self, events: PowerEvents) {
        self.clear_standing_power_interrupts();
        match events {
            PowerEvents::StationTbtt => self.enable_station_tbtt_interrupt(),
        }
    }
    fn mask_all(&mut self) {
        self.mask_all_power_interrupts();
    }
}

#[cfg(test)]
mod tests;
