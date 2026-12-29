//! The power bank's enable word (`MODEM_PWR`) and the one cause a port opens in it.
//!
//! The bank stays closed: no run opens it, since nobody starts a station's beat yet. The vendor opens
//! it together with the beat, and so does the beat's owner, by [`Masked::publish`](crate::Masked::publish).

use oer_ip_espressif_wifi_mac_block::Open;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacPowerInterrupts, RadioAccess,
};
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;

use crate::BankEnable;

/// The events of the power bank a port opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerEvents {
    /// The station's TBTT. The beat itself is a connected station's.
    StationTbtt,
}

/// The power bank of an open MAC, lent to its guard.
pub struct PowerBank<'r, M: RadioPlaces>(&'r mut MacPowerInterrupts<M>);

impl<'r, M: RadioPlaces> PowerBank<'r, M> {
    /// The bank of the MAC that `access` holds open.
    pub const fn of<Q>(access: &'r mut RadioAccess<M, Open<M::WifiMac, Q>>) -> Self {
        Self(access.power_interrupts())
    }
}

impl<M: RadioPlaces> BankEnable for PowerBank<'_, M> {
    type Mask = PowerEvents;

    /// What an earlier run latched is cleared first, by one sample of it.
    fn publish(&mut self, events: PowerEvents) {
        self.0.clear_standing_power_interrupts();
        match events {
            PowerEvents::StationTbtt => self.0.enable_station_tbtt_interrupt(),
        }
    }
    fn mask_all(&mut self) {
        self.0.mask_all_power_interrupts();
    }
}

#[cfg(test)]
mod tests;
