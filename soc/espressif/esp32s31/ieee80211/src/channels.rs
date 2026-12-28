//! The channels of a station's scan.

use oer_protocols_ieee80211_contracts_lower_mac::{Channel, ChannelRefused};
use oer_protocols_ieee80211_core_roles_sta::machine::ScanChannel;
use oer_protocols_radio_regulatory::RegulatoryDomain;

use crate::memory::On;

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
    let mut scan = [ScanChannel::new(*first); N];
    let (mut places, mut rest) = (scan.as_mut_slice(), on.as_slice());
    while let ([place, places_left @ ..], [channel, rest_left @ ..]) = (places, rest) {
        *place = ScanChannel::new(*channel);
        (places, rest) = (places_left, rest_left);
    }
    Ok(scan)
}
