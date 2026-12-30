//! The powers of the channel that the radio is on.
//!
//! A power has two readers: each frame's program, by its rate, and the MAC's own words, by which it
//! answers alone. Both have it of one table, made of the PHY's targets under one ceiling: the least
//! of what the domain permits on the channel, of the board's and the owner's limits, and of the cap
//! that the PHY puts on it. The first and the last are a channel's, so the table is made anew behind
//! each tuned channel, and the MAC takes it before it runs there: its core opens and its receive
//! comes back by the table alone
//! ([`PreparedMac::open`](oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::PreparedMac::open),
//! [`RunQuiet::resume`](crate::run::RunQuiet::resume)).

use oer_ip_espressif_wifi_mac_block::{TxPowerEntry, TxPowerPair, TxPowerTable};
use oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel;
use oer_protocols_radio_regulatory::{Permitted, PowerLimits, QuarterDbm};

/// The powers that the PHY is calibrated for, by rate.
pub trait PowerTargets {
    /// The gain table's indices for `entry`, neither above `ceiling`.
    fn pair(&self, entry: TxPowerEntry, ceiling: QuarterDbm) -> TxPowerPair;
}

/// The powers of one channel at a time, with what they are made of.
pub struct ChannelPowers<T> {
    targets: T,
    limits: PowerLimits,
    table: TxPowerTable,
}

impl<T: PowerTargets> ChannelPowers<T> {
    /// Those of `channel`, on which the PHY puts no cap that is known yet.
    pub fn new(targets: T, limits: PowerLimits, channel: Permitted<RegulatedChannel>) -> Self {
        let table = table(&targets, limits, channel, None);
        Self {
            targets,
            limits,
            table,
        }
    }

    /// Made anew for `channel`, tuned, on which the PHY puts `cap`.
    pub fn tuned(&mut self, channel: Permitted<RegulatedChannel>, cap: Option<QuarterDbm>) {
        self.table = table(&self.targets, self.limits, channel, cap);
    }

    /// The table of both readers.
    pub const fn table(&self) -> &TxPowerTable {
        &self.table
    }
}

/// The table of `targets` on `channel`.
fn table(
    targets: &impl PowerTargets,
    limits: PowerLimits,
    channel: Permitted<RegulatedChannel>,
    cap: Option<QuarterDbm>,
) -> TxPowerTable {
    let permitted = channel.tx_ceiling(limits).quarter_dbm();
    let ceiling = cap.map_or(permitted, |cap| permitted.min(cap));
    TxPowerTable::new(TxPowerEntry::every().map(|entry| targets.pair(entry, ceiling)))
}

#[cfg(test)]
mod tests;
