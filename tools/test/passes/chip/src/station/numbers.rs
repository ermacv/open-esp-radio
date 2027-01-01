//! The numbers of a station's port and of its network: those of the station's image for speed
//! (`hil/images/station/Cargo.toml`, `soc/espressif/esp32s31/ieee80211/src/memory.rs`).

use oer_protocols_ieee80211_contracts_lower_mac::ChannelWidth;
use oer_protocols_ieee80211_core_datapath::engine::StationLayout;

pub(crate) const RING: usize = 32;
/// The receive window, and the longest chain that is sent.
pub(crate) const WINDOW: usize = 32;
pub(crate) const CHAIN: usize = 32;
/// The received units that the network has at once, and its places to copy into.
pub(crate) const UNITS: usize = 8;
pub(crate) const COPIES: usize = 4;
/// Those that a controller has at once.
const HEARD: usize = 4;
pub(crate) const STAGING: usize = WINDOW + UNITS + HEARD + 1;
pub(crate) const RECEIVED: usize = RING + STAGING + 3;
/// A chain on the air and one that is gathered meanwhile, a frame of the engine's own and one of the station's.
pub(crate) const BUFFERS: usize = 2 * CHAIN + 2;
/// The buffers that the network fills at once.
pub(crate) const LENT: usize = CHAIN + 4;
/// The places of a unit over several buffers.
pub(crate) const LONG: usize = 4;
pub(crate) const LONG_OCTETS: usize = 4_992;
pub(crate) const GROUPS: usize = 2;
/// The neighbors of the network: the image's.
pub(crate) const NEIGHBORS: usize = 4;
pub(crate) const AGREEMENTS: usize = 4;
pub(crate) type Layout = StationLayout<GROUPS, AGREEMENTS>;
/// Whole chains of whole frames last less than an aggregate may.
pub(crate) const WIDTH: ChannelWidth = ChannelWidth::Mhz40Above;
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
pub(crate) const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 2];
