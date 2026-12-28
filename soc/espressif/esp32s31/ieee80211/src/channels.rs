//! The channels of a station's scan.

use oer_protocols_ieee80211_contracts_lower_mac::{Channel, ChannelRefused};
use oer_protocols_ieee80211_core_roles_sta::association::StaHePower;
use oer_protocols_ieee80211_core_roles_sta::machine::ScanChannel;
use oer_protocols_ieee80211_wire::power::Dbm;
use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};
use oer_protocols_radio_regulatory::RegulatoryDomain;

use crate::memory::On;

/// What a station says of its power to an access point of HE, which this image's set has not: no
/// association sends it.
const NO_HE: StaHePower = StaHePower {
    power_capability: match StaPowerCapability::new(Dbm::new(0), Dbm::new(0)) {
        Ok(power) => power,
        Err(_) => panic!("the two are equal"),
    },
    ul_mu_power: HeUlMuPowerCapability::LEVEL,
};

/// The `channels` that a scan visits, of those that `domain` and the chip have: made in a const item, one
/// that they have not does not build.
///
/// # Errors
///
/// Why the first that is refused is, or that there is none.
pub const fn scanned<const N: usize>(
    domain: &RegulatoryDomain,
    channels: [Channel; N],
) -> Result<[ScanChannel<On>; N], ChannelRefused> {
    let on = match On::all(domain, channels) {
        Ok(on) => on,
        Err(refused) => return Err(refused),
    };
    let [first, ..] = on.as_slice() else {
        return Err(ChannelRefused::Empty);
    };
    let mut scan = [ScanChannel {
        channel: *first,
        he_power: NO_HE,
    }; N];
    let (mut places, mut rest) = (scan.as_mut_slice(), on.as_slice());
    while let ([place, places_left @ ..], [channel, rest_left @ ..]) = (places, rest) {
        place.channel = *channel;
        (places, rest) = (places_left, rest_left);
    }
    Ok(scan)
}
