//! Ownership boundary for the complete cold COEX/PTI transaction.

use crate::{
    radio::coex::{CoexEventId, CoexPti},
    radio::ieee80211::mac::WifiMacColdHal,
    types::MacPti,
};

/// The four OSI coexistence event numbers queried by complete cold init.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCoexEvent {
    Event1,
    Event3,
    Event10,
    Event15,
}

impl MacCoexEvent {
    /// The shared coexistence event this MAC query reads.
    ///
    /// Its priority comes from the radio domain's table, never from a Wi-Fi
    /// constant. The cold values are still required in a Wi-Fi-only build.
    /// Complete `libpp.a[hal_mac.o]::hal_init` passes event three to
    /// `hal_set_rx_ack_pti`, which directly programs the MAC's immediate
    /// RX-ACK scheduler priority. It is not merely a request to a running
    /// Bluetooth coexistence task: keeping RX-ACK at zero lets a pending
    /// ordinary EDCA queue outrank the response transaction.
    ///
    /// SOURCE: complete `libpp.a[hal_mac.o,hal_coex.o]::{
    /// hal_init,hal_set_rx_ack_pti,hal_set_wifi_default_pti,
    /// hal_set_ofdma_sequence_pti}`.
    pub const fn coex_event(self) -> CoexEventId {
        match self {
            Self::Event1 => numbered::<1>(),
            Self::Event3 => numbered::<3>(),
            Self::Event10 => numbered::<10>(),
            Self::Event15 => numbered::<15>(),
        }
    }
}

/// The shared event of number `NUMBER`, checked at the build.
const fn numbered<const NUMBER: u8>() -> CoexEventId {
    const {
        match CoexEventId::new(NUMBER) {
            Some(event) => event,
            None => panic!("no coexistence event has this number"),
        }
    }
}

/// One four-bit priority returned by `_coex_pti_get`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacCoexPti(MacPti);

impl MacCoexPti {
    pub const fn value(self) -> u8 {
        self.0.get() as u8
    }

    const fn pti(self) -> MacPti {
        self.0
    }
}

impl From<CoexPti> for MacCoexPti {
    fn from(pti: CoexPti) -> Self {
        Self(MacPti::from_coex(pti))
    }
}

/// All callback samples consumed by the complete cold COEX setter graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacColdCoexPti {
    rx_ack: MacCoexPti,
    wifi_default: MacCoexPti,
    tb: [MacCoexPti; 7],
    beamforming: [MacCoexPti; 3],
    multi_target: [MacCoexPti; 2],
}

pub trait MacCoexPtiSource {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti;
}

impl MacColdCoexPti {
    /// Query the platform in the exact callback order of complete `hal_init`
    /// and `hal_set_ofdma_sequence_pti`.
    pub fn query<S: MacCoexPtiSource>(source: &mut S) -> Self {
        let rx_ack = source.mac_coex_pti(MacCoexEvent::Event3);
        let wifi_default = source.mac_coex_pti(MacCoexEvent::Event15);
        let tb = [
            source.mac_coex_pti(MacCoexEvent::Event1),
            source.mac_coex_pti(MacCoexEvent::Event3),
            source.mac_coex_pti(MacCoexEvent::Event3),
            source.mac_coex_pti(MacCoexEvent::Event3),
            source.mac_coex_pti(MacCoexEvent::Event1),
            source.mac_coex_pti(MacCoexEvent::Event1),
            source.mac_coex_pti(MacCoexEvent::Event1),
        ];
        let beamforming = [
            source.mac_coex_pti(MacCoexEvent::Event1),
            source.mac_coex_pti(MacCoexEvent::Event3),
            source.mac_coex_pti(MacCoexEvent::Event3),
        ];
        let multi_target = [
            source.mac_coex_pti(MacCoexEvent::Event10),
            source.mac_coex_pti(MacCoexEvent::Event10),
        ];
        Self {
            rx_ack,
            wifi_default,
            tb,
            beamforming,
            multi_target,
        }
    }
}

pub trait MacColdCoexHardware {
    fn initialize_cold_coex(&mut self, pti: MacColdCoexPti);
}

impl MacColdCoexHardware for WifiMacColdHal<'_> {
    fn initialize_cold_coex(&mut self, pti: MacColdCoexPti) {
        self.initialize_coex(
            pti.rx_ack.pti(),
            pti.wifi_default.pti(),
            pti.tb.map(MacCoexPti::pti),
            pti.beamforming.map(MacCoexPti::pti),
            pti.multi_target[0].value(),
            pti.multi_target[1].pti(),
        );
    }
}

#[cfg(test)]
mod tests;
