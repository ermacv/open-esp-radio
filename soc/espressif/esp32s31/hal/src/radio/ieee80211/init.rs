//! The cold preparation of the ESP32-S31's Wi-Fi MAC: the MAC's own, which its unit has
//! ([`AtReset::start`], [`Starting::look`], [`Ready::configure`]), with what this chip answers where
//! it asks beside the MAC.

mod cold;

use crate::radio::ieee80211::client::{PreparedMac, ReadyMac, StartingMac};
use crate::radio::ieee80211::registers::{MacPlacement, RadioAccess, WifiBus, WifiRxDmaRegisters};
use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;
use oer_ip_espressif_wifi_bb_block::registers::dictionaries::LowRate;
use oer_ip_espressif_wifi_mac_block::{
    Addresses, AtReset, Beside, BusClocked, ColdPriorities, DelaySlot, Look, Ready, Starting,
};

pub use self::cold::coex::{MacCoexEvent, MacCoexPti, MacCoexPtiSource, query_cold_priorities};

/// Platform entropy used by the on-chip branch of `hal_he_set_mac_delay`.
///
/// The vendor OS adapter obtains this from its `_random` callback. Keeping it
/// as a narrow trait prevents the MAC crate from borrowing a chip RNG
/// peripheral or depending on the vendor C ABI.
pub trait MacDelayEntropy {
    fn mac_delay_random(&mut self) -> u32;
}

/// Inputs for the role-neutral Wi-Fi MAC cold transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacColdStartConfig {
    pub addresses: Addresses,
    /// The slow clock's period, by its rate as this start measured it.
    pub slow_clock: SlowClockPeriod,
}

/// What the platform answers a cold preparation.
pub trait MacColdSources: MacCoexPtiSource + MacDelayEntropy {}

impl<S: MacCoexPtiSource + MacDelayEntropy> MacColdSources for S {}

/// What the MAC answered to one look at its ready edge.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub enum Started<M: MacPlacement> {
    /// It is ready to be configured.
    Ready(ReadyMac<M>),
    /// Not yet: it is looked at again, or given up.
    Pending(StartingMac<M>),
}

impl<M: MacPlacement> RadioAccess<M, AtReset<M::Mac>> {
    /// The first part of the one cold preparation of this reset: the MAC is asked to start
    /// ([`AtReset::start`]). `walker` is the receive walker's registers, lent for its enable.
    ///
    /// The vendor's `wifi_reset_mac()` after `wifi_clock_enable()` is Wi-Fi's level's: this MAC is
    /// at its reset.
    pub fn begin_cold_start(self, walker: &mut WifiRxDmaRegisters<M>) -> StartingMac<M> {
        self.bring(|mac| mac.start(walker))
    }
}

impl<M: MacPlacement> RadioAccess<M, Starting<M::Mac>> {
    /// The second part: the ready edge, looked at once ([`Starting::look`]). How often and how long
    /// is its caller's.
    pub fn look(self) -> Started<M> {
        let (mac, beside) = self.part();
        match mac.look() {
            Look::Ready(ready) => Started::Ready(beside.with(ready)),
            Look::Pending(starting) => Started::Pending(beside.with(starting)),
        }
    }
}

/// What the MAC's configuration asks of what lies beside it, of this chip: the platform's answers,
/// and Wi-Fi's words of the baseband and of the MAC's timers.
struct Around<'c, M: MacPlacement, S> {
    beside: &'c mut RadioAccess<M, ()>,
    platform: &'c mut S,
    slow_clock: SlowClockPeriod,
}

impl<M: MacPlacement, S: MacColdSources> Beside<M::Mac> for Around<'_, M, S> {
    fn delay(&mut self) -> DelaySlot {
        DelaySlot::from_random(self.platform.mac_delay_random())
    }
    fn low_rate_off(&mut self, bus: BusClocked<'_, M::Mac>) {
        self.beside
            .baseband_rx
            .clocked(&WifiBus::of(bus))
            .set_low_rate(LowRate::Disabled);
    }
    fn follow_slow_clock(&mut self) {
        self.beside
            .power
            .start_timer_update_by_slow_clock(self.slow_clock);
    }
    fn priorities(&mut self) -> ColdPriorities {
        query_cold_priorities(self.platform)
    }
}

impl<M: MacPlacement> RadioAccess<M, Ready<M::Mac>> {
    /// The last part: the role-neutral configuration of the MAC, one stretch without a wait
    /// ([`Ready::configure`], whose order it is). `platform` answers what the platform gives,
    /// `walker` is the receive walker's registers.
    pub fn configure<S: MacColdSources>(
        self,
        walker: &mut WifiRxDmaRegisters<M>,
        platform: &mut S,
        config: MacColdStartConfig,
    ) -> PreparedMac<M> {
        let (mac, mut beside) = self.part();
        let mut around = Around {
            beside: &mut beside,
            platform,
            slow_clock: config.slow_clock,
        };
        let mac = mac.configure(walker, &mut around, config.addresses);
        beside.with(mac)
    }
}

#[cfg(test)]
mod tests;
