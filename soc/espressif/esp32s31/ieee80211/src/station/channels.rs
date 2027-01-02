//! The channels of a station: those of its scan, and the wide ones of a join.

use oer_ip_espressif_wifi_mac_block::MINIMUM_TX_POWER;
use oer_protocols_ieee80211_contracts_lower_mac::{Channel, ChannelRefused, InstanceChannel};
use oer_protocols_ieee80211_core_roles_sta::association::{HePowerError, StaHePower};
use oer_protocols_ieee80211_core_roles_sta::machine::{ScanChannel, ScanChannels};
use oer_protocols_radio_regulatory::{Mbm, RegulatoryDomain};

use super::On;
use crate::parts;

/// The channels of a scan, and the most that the application lets the radio send at: a request on one of them
/// says its powers, which that cap bounds.
pub struct Scan<const N: usize, C: InstanceChannel = On> {
    channels: [ScanChannel<C>; N],
    first: C,
    cap: Option<Mbm>,
}

impl<const N: usize, C: InstanceChannel> Scan<N, C> {
    /// Its first channel.
    pub const fn first(&self) -> C {
        self.first
    }

    /// It as the station is lent it for good; `None` of one without a channel, which [`scanned`] does not make.
    pub const fn lent(&'static self) -> Option<Scanning<C>> {
        match ScanChannels::new(&self.channels) {
            Some(channels) => Some(Scanning {
                channels,
                cap: self.cap,
            }),
            None => None,
        }
    }
}

/// A [`Scan`], lent.
#[derive(Clone, Copy)]
pub struct Scanning<C: InstanceChannel = On> {
    pub(crate) channels: ScanChannels<C>,
    pub(crate) cap: Option<Mbm>,
}

/// Why a scan is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanRefused {
    Channel(ChannelRefused),
    /// The powers of a channel under the cap cannot be said in a request.
    Power(HePowerError),
}

/// What a request on `channel` says of its powers under `cap`: of HE's, for other requests say none.
///
/// The cap that the PHY puts on a channel is not in it, for the PHY says it as it has tuned: channel 14 alone
/// has one.
const fn powers(channel: On, cap: Option<Mbm>) -> Result<StaHePower, HePowerError> {
    let permitted = channel.supported().permitted();
    let ceiling = permitted.tx_ceiling(parts::power_limits(cap)).quarter_dbm();
    let quarters = parts::TARGETS.he(ceiling);
    let mut whole = [MINIMUM_TX_POWER; 10];
    let (mut places, mut rest) = (whole.as_mut_slice(), quarters.as_slice());
    while let ([place, later @ ..], [power, behind @ ..]) = (places, rest) {
        *place = power.dbm();
        (places, rest) = (later, behind);
    }
    StaHePower::new(MINIMUM_TX_POWER, whole)
}

/// The `channels` that a scan visits, of those that `domain` and the chip have, with nothing sent above `cap`:
/// made in a const item, one that they have not does not build.
///
/// # Errors
///
/// Why the first that is refused is, or that there is none.
pub const fn scanned<const N: usize>(
    domain: &RegulatoryDomain,
    channels: [Channel; N],
    cap: Option<Mbm>,
) -> Result<Scan<N>, ScanRefused> {
    match On::all(domain, channels) {
        Ok(on) => scan_of(on, &on, cap),
        Err(refused) => Err(ScanRefused::Channel(refused)),
    }
}

/// The scan of the channels `of`, which are `on` as the chip tunes to them.
pub(crate) const fn scan_of<C: InstanceChannel, const N: usize>(
    of: [C; N],
    on: &[On; N],
    cap: Option<Mbm>,
) -> Result<Scan<N, C>, ScanRefused> {
    let ([first, ..], [tuned, ..]) = (of.as_slice(), on.as_slice()) else {
        return Err(ScanRefused::Channel(ChannelRefused::Empty));
    };
    let (first, tuned) = (*first, *tuned);
    let mut scan = [match powers(tuned, cap) {
        Ok(power) => ScanChannel::of_set(first, power),
        Err(refused) => return Err(ScanRefused::Power(refused)),
    }; N];
    let (mut places, mut rest, mut as_tuned) = (scan.as_mut_slice(), of.as_slice(), on.as_slice());
    while let ([place, places_left @ ..], [channel, rest_left @ ..], [tuned, tuned_left @ ..]) =
        (places, rest, as_tuned)
    {
        *place = match powers(*tuned, cap) {
            Ok(power) => ScanChannel::of_set(*channel, power),
            Err(refused) => return Err(ScanRefused::Power(refused)),
        };
        (places, rest, as_tuned) = (places_left, rest_left, tuned_left);
    }
    Ok(Scan {
        channels: scan,
        first,
        cap,
    })
}

/// The 40 MHz `channels` that a join may tune, of those that `domain` and the chip have: made in a const item, as
/// [`scanned`].
///
/// # Errors
///
/// Why the first that is refused is, or that there is none.
pub const fn wide<const N: usize>(
    domain: &RegulatoryDomain,
    channels: [Channel; N],
) -> Result<[On; N], ChannelRefused> {
    let on = match On::all(domain, channels) {
        Ok(on) => on,
        Err(refused) => return Err(refused),
    };
    match on.as_slice().first_chunk() {
        Some(all) => Ok(*all),
        None => Err(ChannelRefused::Empty),
    }
}
