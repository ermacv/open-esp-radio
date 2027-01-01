//! The powers of the channel that the radio is on.
//!
//! A power has two readers: each frame's program, by its rate, and the MAC's own words, by which it
//! answers alone. Both have it of one table, made of the PHY's targets under one ceiling: the least
//! of what the domain permits on the channel, of the board's and the owner's limits, of the cap
//! that the PHY puts on it, and of what the station's network lets it send at. The table is made anew
//! behind each tuned channel and each word of the network. Behind a channel and the MAC takes it before it runs there: its core opens and its receive
//! comes back by the table alone
//! ([`PreparedMac::open`](oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::PreparedMac::open),
//! [`RunQuiet::resume`](crate::run::RunQuiet::resume)).

use oer_ip_espressif_wifi_mac_block::{MINIMUM_TX_POWER, TxPowerEntry, TxPowerPair, TxPowerTable};
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel;
use oer_protocols_ieee80211_wire::network_power::NetworkPower;
use oer_protocols_radio_regulatory::{Mbm, Permitted, PowerLimits, QuarterDbm};

/// The powers that the PHY is calibrated for, by rate.
pub trait PowerTargets {
    /// The gain table's indices for `entry`, neither above `ceiling`.
    fn pair(&self, entry: TxPowerEntry, ceiling: QuarterDbm) -> TxPowerPair;
}

/// The powers of one channel at a time, with what they are made of.
pub struct ChannelPowers<T> {
    targets: T,
    limits: PowerLimits,
    /// What the channel permits, under the board's and the owner's limits and the PHY's cap.
    channel: QuarterDbm,
    /// What the station's network lets it send at.
    network: NetworkPower,
    table: TxPowerTable,
}

impl<T: PowerTargets> ChannelPowers<T> {
    /// Those of `channel`, on which the PHY puts no cap that is known yet.
    pub fn new(targets: T, limits: PowerLimits, channel: Permitted<RegulatedChannel>) -> Self {
        let channel = permitted(limits, channel, None);
        Self {
            table: table(&targets, channel),
            targets,
            limits,
            channel,
            network: NetworkPower::Unlimited,
        }
    }

    /// Those of the first channel of a run, which no network limits: [`Self::tuned`].
    pub fn started(&mut self, channel: Permitted<RegulatedChannel>, cap: Option<QuarterDbm>) {
        self.network = NetworkPower::Unlimited;
        self.tuned(channel, cap);
    }

    /// Made anew for `channel`, tuned, on which the PHY puts `cap`.
    pub fn tuned(&mut self, channel: Permitted<RegulatedChannel>, cap: Option<QuarterDbm>) {
        self.channel = permitted(self.limits, channel, cap);
        self.make();
    }

    /// Made anew under the limit `network` of the station's network, which holds until the next one.
    pub fn limited(&mut self, network: NetworkPower) {
        self.network = network;
        self.make();
    }

    fn make(&mut self) {
        let ceiling = match self.network {
            NetworkPower::Unlimited => self.channel,
            NetworkPower::AtMost(most) => self.channel.min(conducted(most, self.limits)),
        };
        self.table = table(&self.targets, ceiling);
    }

    /// The table of both readers.
    #[optimize(speed)] pub const fn table(&self) -> &TxPowerTable {
        &self.table
    }
}

/// The most that `channel` permits under `limits` and the PHY's `cap`.
fn permitted(
    limits: PowerLimits,
    channel: Permitted<RegulatedChannel>,
    cap: Option<QuarterDbm>,
) -> QuarterDbm {
    let permitted = channel.tx_ceiling(limits).quarter_dbm();
    cap.map_or(permitted, |cap| permitted.min(cap))
}

/// What the radio may conduct for its antenna to radiate `most`.
///
/// DEPARTURE: IEEE Std 802.11-2024, 11.7.6: a station shall send at no more than its network's maximum. Where that is
/// below the least that the radio sends at, we send at the least and stay in the network. By the owner's word
/// (2026-12-31): the other way is to leave a network that may be served all the same.
fn conducted(most: Dbm, limits: PowerLimits) -> QuarterDbm {
    let of = |power: Dbm| Mbm::new(i32::from(power.get()).saturating_mul(MBM_PER_DBM));
    let radiated = of(most).less(limits.antenna_gain).quarter_dbm();
    radiated.max(of(MINIMUM_TX_POWER).quarter_dbm())
}

const MBM_PER_DBM: i32 = 100;

/// The table of `targets` under `ceiling`.
fn table(targets: &impl PowerTargets, ceiling: QuarterDbm) -> TxPowerTable {
    TxPowerTable::new(TxPowerEntry::every().map(|entry| targets.pair(entry, ceiling)))
}

#[cfg(test)]
mod tests;
