//! Ownership boundary for the complete cold COEX/PTI transaction.

use crate::{
    radio::coex::{CoexEventId, CoexPti},
    types::MacPti,
};
use oer_ip_espressif_wifi_mac_block::ColdPriorities;
use oer_portable_values_bounded::bits::U32;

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
    const fn pti(self) -> MacPti {
        self.0
    }
}

impl From<CoexPti> for MacCoexPti {
    fn from(pti: CoexPti) -> Self {
        // The field holds every number below sixteen, checked by the `From`
        // where it is monomorphized.
        Self(MacPti::from_bits(U32::from(pti.index())))
    }
}

pub trait MacCoexPtiSource {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti;
}

/// Ask the platform for a cold MAC's priorities, in the exact callback order of
/// complete `hal_init` and `hal_set_ofdma_sequence_pti`.
pub fn query_cold_priorities<S: MacCoexPtiSource>(source: &mut S) -> ColdPriorities {
    use MacCoexEvent::{Event1, Event3, Event10, Event15};
    // An array's elements are asked for in their order.
    let mut ask = |event| source.mac_coex_pti(event).pti();
    let receive_ack = ask(Event3);
    let default = ask(Event15);
    let trigger_based = [Event1, Event3, Event3, Event3, Event1, Event1, Event1].map(&mut ask);
    let beamforming = [Event1, Event3, Event3].map(&mut ask);
    let multi_target = [Event10, Event10].map(&mut ask);
    ColdPriorities {
        receive_ack,
        default,
        trigger_based,
        beamforming,
        multi_target,
    }
}

#[cfg(test)]
mod tests;
