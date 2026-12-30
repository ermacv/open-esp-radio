//! The cold preparation of the ESP32-S31's Wi-Fi MAC: the MAC's own, which its unit has
//! ([`AtReset::start`], [`Starting::look`], [`Ready::configure`]), with what this chip answers where
//! it asks beside the MAC.

use crate::client::{PreparedMac, ReadyMac, StartingMac};
use crate::last_buffer::LAST_BUFFER;
use crate::places::MacPlaces;
use crate::registers::{RadioAccess, WifiRxDmaRegisters, WithMac};
use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;
use oer_ip_espressif_wifi_bb_block::registers::dictionaries::LowRate;
use oer_ip_espressif_wifi_mac_block::{
    Addresses, AtReset, Beside, ColdPriorities, DelaySlot, LastBufferRules, Look, Mac, Pti, Ready,
    RxUnitsPerInterrupt, Starting,
};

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

/// The priority that the vendor's table gives event `EVENT`, as the MAC's fields hold it.
const fn pti<const EVENT: usize>() -> Pti {
    const {
        let priority = oer_soc_espressif_family_radio_coex::priority::<EVENT>();
        match Pti::new(priority.index().to_u32()) {
            Some(pti) => pti,
            None => panic!("a priority of the table has the field's four bits"),
        }
    }
}

/// The priorities of a cold MAC: the entries of the vendor's table that he asks of his system, each
/// by its event's number. A build with Wi-Fi alone needs them too: the acknowledgement's, event
/// three, goes to the MAC's scheduler, where a zero lets a pending ordinary queue outrank the
/// response to a frame.
///
/// SOURCE: complete `libpp.a[hal_mac.o,hal_coex.o]::{hal_init,hal_set_rx_ack_pti,
/// hal_set_wifi_default_pti,hal_set_ofdma_sequence_pti}`; `BLOB_LIBCOEX_PTI_TABLE`.
const COLD_PRIORITIES: ColdPriorities = ColdPriorities {
    receive_ack: pti::<3>(),
    default: pti::<15>(),
    trigger_based: [
        pti::<1>(),
        pti::<3>(),
        pti::<3>(),
        pti::<3>(),
        pti::<1>(),
        pti::<1>(),
        pti::<1>(),
    ],
    beamforming: [pti::<1>(), pti::<3>(), pti::<3>()],
    multi_target: [pti::<10>(), pti::<10>()],
};

/// What the MAC answered to one look at its ready edge.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub enum Started<M: MacPlaces> {
    /// It is ready to be configured.
    Ready(ReadyMac<M>),
    /// Not yet: it is looked at again, or given up.
    Pending(StartingMac<M>),
}

impl<M: MacPlaces> RadioAccess<M, AtReset<M::WifiMac>> {
    /// The first part of the one cold preparation of this reset: the MAC is asked to start
    /// ([`AtReset::start`]). `walker` is the receive walker's registers, lent for its enable.
    ///
    /// The vendor's `wifi_reset_mac()` after `wifi_clock_enable()` is Wi-Fi's level's: this MAC is
    /// at its reset.
    pub fn begin_cold_start(self, walker: &mut WifiRxDmaRegisters<M>) -> StartingMac<M> {
        self.bring(|mac| mac.start(walker))
    }
}

impl<M: MacPlaces> RadioAccess<M, Starting<M::WifiMac>> {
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

/// What the MAC's configuration asks of what lies beside it, of this chip: the platform's answer,
/// and Wi-Fi's words of the baseband and of the MAC's timers.
struct Around<'c, M: MacPlaces, S> {
    beside: &'c mut RadioAccess<M, ()>,
    platform: &'c mut S,
    slow_clock: SlowClockPeriod,
}

impl<M: MacPlaces, S: MacDelayEntropy> Beside<M::WifiMac> for Around<'_, M, S> {
    const PRIORITIES: ColdPriorities = COLD_PRIORITIES;
    const LAST_BUFFER: LastBufferRules = LAST_BUFFER;

    fn delay(&mut self) -> DelaySlot {
        DelaySlot::from_random(self.platform.mac_delay_random())
    }
    fn low_rate_off(&mut self, mac: &Mac<M::WifiMac>) {
        self.beside
            .baseband_rx
            .opened(WithMac::of(mac))
            .set_low_rate(LowRate::Disabled);
    }
    fn follow_slow_clock(&mut self, mac: &Mac<M::WifiMac>) {
        self.beside
            .power
            .opened(WithMac::of(mac))
            .start_timer_update_by_slow_clock(self.slow_clock);
    }
}

impl<M: MacPlaces> RadioAccess<M, Ready<M::WifiMac>> {
    /// The last part: the role-neutral configuration of the MAC, one stretch without a wait
    /// ([`Ready::configure`], whose order it is). `platform` gives the random number of the delay,
    /// `walker` is the receive walker's registers, `units` how many of one PPDU's units one interrupt
    /// tells of.
    pub fn configure<S: MacDelayEntropy>(
        self,
        walker: &mut WifiRxDmaRegisters<M>,
        platform: &mut S,
        config: MacColdStartConfig,
        units: RxUnitsPerInterrupt,
    ) -> PreparedMac<M> {
        let (mac, mut beside) = self.part();
        let mut around = Around {
            beside: &mut beside,
            platform,
            slow_clock: config.slow_clock,
        };
        let mac = mac.configure(walker, &mut around, config.addresses, units);
        beside.with(mac)
    }
}

#[cfg(test)]
mod tests;
