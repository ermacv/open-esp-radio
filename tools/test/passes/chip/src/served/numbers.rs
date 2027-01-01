//! The numbers of an access point's port and of its network: those of its image (`hil/images/access-point/Cargo.toml`,
//! `soc/espressif/esp32s31/ieee80211/src/access_point.rs` and `memory.rs`), but for the network's neighbors.

use oer_protocols_ieee80211_contracts_lower_mac::ChannelWidth;
use oer_protocols_ieee80211_core_datapath::engine::AccessPointLayout;

use crate::cases::CLIENTS;

pub(crate) const RING: usize = 32;
/// The receive window, and the longest chain that is sent.
pub(crate) const WINDOW: usize = 32;
pub(crate) const CHAIN: usize = 32;
/// The received units that the network has at once, and its places to copy into.
pub(crate) const UNITS: usize = 8;
pub(crate) const COPIES: usize = 4;
/// Those that a controller has at once.
pub(crate) const HEARD: usize = 4;
pub(crate) const STAGING: usize = WINDOW + UNITS + HEARD + 1;
pub(crate) const RECEIVED: usize = RING + STAGING + 3;
/// A chain on the air and one that is gathered meanwhile, three frames of the engine's own, a beacon and a Probe Response
/// among them, and four of the access point's.
pub(crate) const BUFFERS: usize = 2 * CHAIN + 7;
/// The buffers that the network fills at once.
pub(crate) const LENT: usize = CHAIN + 4;
/// The places of a unit over several buffers.
pub(crate) const LONG: usize = 4;
pub(crate) const LONG_OCTETS: usize = 4_992;
pub(crate) const GROUPS: usize = 1;
/// The neighbors of the network: one for each client and one more. The image has four, with which fifteen clients that are
/// sent to by turns would be asked for anew all the while.
pub(crate) const NEIGHBORS: usize = CLIENTS + 1;
pub(crate) const AGREEMENTS: usize = 8;
/// Those of them that go to a client's TID 0 alone.
pub(crate) const FOR_BEST_EFFORT: u8 = 4;
pub(crate) type Layout = AccessPointLayout<CLIENTS, GROUPS, AGREEMENTS>;
pub(crate) const WIDTH: ChannelWidth = ChannelWidth::Mhz20;
/// Of a station, which nobody is here, and of the access point.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];
pub(crate) const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 1];
