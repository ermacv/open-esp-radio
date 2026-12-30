//! Where the radio's parts lie: the sum of what the PHY's operations and the port's are written over.

use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::places::MacPlaces;
use oer_soc_espressif_esp32s31_drivers_radio_phy::places::PhyPlaces;

/// The places of the whole radio: the chip's by default, or a journal's in a test.
pub trait RadioPlaces: PhyPlaces + MacPlaces {}

impl<P: PhyPlaces + MacPlaces> RadioPlaces for P {}
