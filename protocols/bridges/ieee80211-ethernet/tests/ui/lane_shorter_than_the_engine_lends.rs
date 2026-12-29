#![no_std]
use oer_portable_memory_hand_over::AtomicWaker;
use oer_protocols_bridges_ieee80211_ethernet::Radio;
use oer_protocols_ieee80211_core_datapath::network::{Holds, OnItsOwnHart};
use oer_protocols_network_contracts_ethernet::NoPlace;
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};

const LENT: usize = 4;
type Net<const BUFFERS: usize, const LANE: usize> =
    Radio<'static, ModelRoom, ModelLent, NoPlace, 1, 1500, BUFFERS, 2, 1, LANE, AtomicWaker, AtomicWaker, OnItsOwnHart>;

// The network has a cell for each buffer that the engine has out at once.
#[cfg(not(ui_reject))]
pub const HOLDS: () = Holds::<Net<LENT, 9>, ModelRoom, 1, 1500, LENT>::PROVEN;
#[cfg(ui_reject)]
pub const HOLDS: () = Holds::<Net<{ LENT - 1 }, 8>, ModelRoom, 1, 1500, LENT>::PROVEN;
// ui-error@outside: E0080: evaluation panicked: the network has room for every buffer the engine has out at once: LENT <= BUFFERS
